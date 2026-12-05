//! 串流运行时（M2-T01 单端口 + M1.1 加密 + PIN + 信任库 + 输入回传）：
//! 握手 / 视频 / 输入全部复用同一个 UDP 端口（对齐设计裁决的单端口语义；
//! 默认端口 48010，主机自定义端口下为设备宣告端口——host_listen_port 裁决），
//! 数据报由 `hermitix_transport::secure::stream_kind` 按 magic + stream 字节分流。
//! Host：绑定宣告端口 → 握手 → 加密捕获发送；同一 socket 上解密回传输入并注入系统。
//! Client：握手 → 校验信任库 → 解密显示；UI 事件经加密通道回传（与视频同一端口）。

use hermitix_audio::{
    AUDIO_FRAME_SAMPLES, AudioCapturer, AudioJitterBuffer, AudioPlayer, frame_from_bytes,
    frame_to_bytes,
};
use hermitix_capture::Capturer;
#[cfg(windows)]
use hermitix_capture::dxgi::{DxgiCapturer, desktop_texture_format, expected_desktop_format};
#[cfg(windows)]
use hermitix_capture::gpu::GpuConverter;
#[cfg(windows)]
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
#[cfg(windows)]
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use hermitix_core::{
    CaptureBackend, ColorDepth, ColorSpace, Config, DeviceInfo, DisplayMode, DisplayReport,
    FrameMeta, HermitixError, HostCommand, HostCommandOutcome, HostCommandReport, HostCredential,
    InputEvent, LoginOutcome, LoginReport, MediaKind,
    Result, ScreenMode, VideoDecoderChoice, VideoEncoderChoice, append_frame_meta, consts,
    tag_payload, strip_frame_meta, unpack_payload,
};
use hermitix_input::Injector;
#[cfg(windows)]
use hermitix_media::mf::{H264Encoder, HevcMain10Encoder};
use hermitix_media::{VideoDecoder, VideoEncoder, select_decoder, select_encoder};
use hermitix_session::{
    DeviceIdentity, HandshakeInitiator, HandshakeResponder, HostSessionState, SessionContext,
    TrustCheck, TrustStore, ACK_INPUT_CAP_FLAG_NO_WIN, HELLO_CAP_FLAG_HEVC,
};
use hermitix_transport::secure::{
    CredFlow, CredPacket, CommandFlow, CommandPacket, DisplayFlow, DisplayPacket,
    SecureAudioReceiver, SecureAudioSender, SecureCommandReceiver, SecureCommandSender,
    SecureCredentialReceiver, SecureCredentialSender, SecureDisplayReceiver, SecureDisplaySender,
    SecureFrameReceiver, SecureFrameSender, SecureInputReceiver, SecureInputSender, SecureNackReceiver,
    SecureNackSender, StreamKind, stream_kind,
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

/// 主机输入能力位（ACK 尾字节）：本进程作为主机能发送的能力位。
///
/// 语义边界（诚实设计，与 hermitix-input `probe_host_unsupported_mods` 一致）：
/// OS 级吞键（如锁屏安全桌面吞修饰组合、Linux 会话环境吞 Win 修饰）无法
/// 无副作用地实测，一律不在此预判——权威反馈保留在 Nack 通道（设计 4.7）。
/// 此处只装填协议层可保证的事实的位；当前事实集为空（返回 0）。
pub(crate) fn host_input_caps_bits() -> u8 {
    let unsupported = hermitix_input::probe_host_unsupported_mods();
    let mut bits = 0u8;
    if unsupported.contains(hermitix_core::Mods::WIN) {
        bits |= ACK_INPUT_CAP_FLAG_NO_WIN;
    }
    bits
}

/// v0.7.1 鼠标/画面卡顿修复：线程优先级档位（跨平台语义；非 Windows 空操作）。
#[derive(Debug, Clone, Copy)]
enum ThreadPriority {
    /// 输入注入线程：唤醒即注入，不与采集/编码抢时间片（鼠标跟手性）。
    Input,
    /// 采集/收发线程：节拍器线程，不能被解码/编码侧反压拖垮（画面流畅性）。
    Media,
}

/// v0.7.1 鼠标/画面卡顿修复：提升当前线程优先级（仅 Windows；失败仅记日志）。
///
/// 根因：输入注入、采集编码、客户端收发三类线程默认同为 NORMAL 优先级——
/// 主机软编（JPEG q80 @1080p 约 10ms/帧）或客户端解码吃满 CPU 时，Windows
/// 调度抖动直接表现为鼠标迟滞一跳一跳、画面节奏不均（用户报障「鼠标漂移
/// 卡顿」「远程桌面模糊卡顿」的卡顿侧根因）。输入线程绝大多数时间阻塞在
/// 收包上，取最高优先无饥饿风险；采集/收发线程取高于正常保住帧节拍。
fn raise_thread_priority(level: ThreadPriority) {
    #[cfg(windows)]
    {
        use windows::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
            THREAD_PRIORITY_HIGHEST,
        };
        let prio = match level {
            ThreadPriority::Input => THREAD_PRIORITY_HIGHEST,
            ThreadPriority::Media => THREAD_PRIORITY_ABOVE_NORMAL,
        };
        if let Err(e) = unsafe { SetThreadPriority(GetCurrentThread(), prio) } {
            tracing::debug!("提升线程优先级失败（不影响功能，保持默认优先级）: {e}");
        }
    }
    #[cfg(not(windows))]
    let _ = level;
}
/// v0.7.1 远程登录卡死修复：握手回报主机桌面不可见（RDP 占用/锁屏安全桌面/
/// 未知）时，客户端首帧宽限——用户在引导卡内阅读指引并完成凭证登录需要时间，
/// 此前 10s 宽限会在用户输完口令前就把会话拆掉（观感即「登录卡死」）。
/// 宽限有界：超限仍无首帧照常拆会话，不会对真死主机无限等待。
const GUIDE_FIRST_FRAME_GRACE: Duration = Duration::from_secs(120);
/// 主机侧采集宽限（与 GUIDE_FIRST_FRAME_GRACE 同源）：登录界面/会话 0/
/// 桌面被远控占用时截屏被拒属环境性失败——凭证登录与桌面交还的恢复窗口
/// 内保持会话不拆，桌面恢复后重建采集管线自然续推。有界，超限终断。
const CAPTURE_GRACE: Duration = GUIDE_FIRST_FRAME_GRACE;
/// v0.7.1 远程登录卡死修复：凭证登录在途（主机 LogonUserW + tscon 交还控制台，
/// 桌面切换期间采集暂停超过 10s/12s 属预期）时，看门狗暂停拆会话的宽限上限；
/// 超限仍无帧照常拆，防止主机真死时无限等待。
const AUTH_STALL_GRACE: Duration = Duration::from_secs(45);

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
    /// Host 推送侧每秒诊断行（v0.4.0.1 修复引入）：只进日志面板，
    /// **不刷新远程协助页状态行**——状态行保留「已连接 xx」摘要，
    /// fps/码率由 host_stats 标签展示（Stats 的同源数据）。
    HostTick(String),
    /// 音频子系统状态文本（就绪 / 不可用 / 静音）。
    AudioStatus(String),
    /// Client 音频抖动缓冲水位（毫秒）。
    AudioLevel(u32),
    /// 自动更新结构化阶段（UI 分发 describe() 文案并联动设置页按钮）。
    Update(crate::updater::UpdatePhase),
    /// 一次检查完成，回写 last_update_check（Unix 秒；主线程落盘）。
    UpdateCheckStamp(u64),
    /// 会话阶段切换：UI 依此切页并更新大状态文本。
    Phase(Phase),
    /// 主机回报的会话状态（M4-A/v0.3.6）：客户端据此在主机桌面不可见
    /// （RDP 占用/锁屏安全桌面/未知）时弹出 M4-B 登录引导卡片，
    /// 而不是静默推纯色画面让用户以为应用坏了。
    HostState(HostSessionState),
    /// 主机输入能力位（ACK 尾字节，按键映射 P4）：bit0 =
    /// [`ACK_INPUT_CAP_FLAG_NO_WIN`] 表示主机侧 WIN 修饰一定不可注入。
    /// UI 依此把组合工具条中依赖 WIN 的按钮置灰预提示（不静默丢失点击）；
    /// 旧主机（44/43/42/41 字节 ACK）恒 0，行为与接线前一致。
    HostInputCaps(u8),
    /// M4-C 凭证登录结果（Host 校验后回传 / 主机侧自身留痕）：
    /// 客户端据此更新引导卡片状态行与下一步动作。
    LoginReport(LoginReport),
    /// M4-E 显示模式回执（Host 执行切换/会话建立时的拓扑快照）：
    /// 客户端据此更新观看页显示模式下拉与状态行（含拒绝/回退原因）。
    DisplayReport(DisplayReport),
    /// R6 P2（v0.11）复制模式镜像标记（Host FrameMeta.mirror → Client）：
    /// true = 主机「复制」显示模式，客户端把画面铺满观看窗（镜像显示器
    /// 语义）+ 输入坐标映射同步切铺满算法；仅在标记变化时发送（防每帧
    /// UI 刷屏）。
    MirrorView(bool),
    /// R3 主机指令回执（Host 受理/失败后回传 / 主机侧自身留痕）：
    /// 客户端据此在观看页提示「主机正在重启，几秒后断开，将自动重连」。
    HostCommandReport(HostCommandReport),
    /// 启动期失败（带类型，UI 决定展示位与文案）。
    Failed(FailKind, String),
    /// 运行期非致命错误（注入失败/解码失败等，仅状态栏提示）。
    Error(String),
    /// 输入回执（v0.6，Host → Client）：主机注入失败（未知键名/不支持组合），
    /// 携带被拒输入包线序号与分类原因。客户端据 seq 关联自检 ping 的映射
    /// 条目（超时未收到通路时标「未在对端生效」），其余情况按 3s 非模态
    /// toast 提示（按键映射 4.7 边界表）。
    InputNack(hermitix_transport::secure::InputNack),
    /// 托盘图标交互：恢复主窗口（左键/双击/菜单「显示主窗口」）。
    TrayShow,
    /// 托盘菜单「退出」：与 win.quit 动作等价（同步落盘 → 停会话 → 退出）。
    TrayQuit,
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
    /// 客户端：观看中会话因网络中断，正在自动重连（保持观看页）。
    Reconnecting { target: String, attempt: u32 },
}

/// 启动期失败分类（对应原型 P5 异常态）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailKind {
    /// 配对码不一致（握手期校验往返拒绝）。
    PinMismatch,
    /// 互信失效（v0.4.3）：对端撤销互信或配对码已更新，需重新配对。
    RePair,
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
        // v0.4.3：互信被对端撤销 / 配对码已轮换——「重新配对」而非「核对当前码」。
        HermitixError::TrustRevoked(m) => (FailKind::RePair, m.clone()),
        HermitixError::Network(m) if is_timeout_message(m) => (
            FailKind::Timeout,
            format!(
                "连接超时：{m}。请确认主机已开启共享；首次使用请检查防火墙是否放行 Hermitix Twin"
            ),
        ),
        other => (FailKind::Other, format!("{other}")),
    }
}

/// 确定性错误：重试不会变好（配对码/指纹/协议参数），只报错不自动重连。
fn is_permanent_error(e: &HermitixError) -> bool {
    matches!(
        e,
        HermitixError::PinMismatch
            | HermitixError::TrustRevoked(_)
            | HermitixError::Protocol(_)
            | HermitixError::InvalidArgument(_)
            | HermitixError::Config(_)
    )
}

/// 观看中会话断线后的自动重连退避：1s 起翻倍，8s 封顶（attempt 从 1 开始）。
fn reconnect_backoff(attempt: u32) -> Duration {
    let shift = attempt.saturating_sub(1).min(3);
    Duration::from_secs(1 << shift)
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

/// accept 阶段的暂态连接重置（Windows WSAECONNRESET 10054 / WSAENETRESET 10053）：
/// UDP 无连接，此错误来自上一次 send_to 命中对端已关闭端口后内核排入的
/// ICMP 「端口不可达」回执——**与主机服务能力无关**。旧行为把它当致命错误，
/// 一次客户端异常断线（ICMP 排队）就令主机线程退出、端口释放、后续所有
/// 客户端连不上（v0.4.7 实测：单进程 E2E 中重连即刻复现）。改为与超时
/// 同类：记录一句状态后继续 accept。
fn is_conn_reset_message(message: &str) -> bool {
    let lower = message.to_lowercase();
    lower.contains("10054")
        || lower.contains("10053")
        || lower.contains("connection reset")
        || lower.contains("强迫关闭")
        || lower.contains("reset by peer")
}

/// 连接目标是否本机回环（客户端与主机同机的判据）：同机场景客户端若绑定
/// 主机同端口，HELLO 会环回给自己——见 `connect_once` 的端口选择注释。
fn is_loopback_host(host: &str) -> bool {
    host.starts_with("127.")
        || host == "::1"
        || host == "[::1]"
        || host.eq_ignore_ascii_case("localhost")
}

/// 主机侧信任门（v0.4.3）：accept 时按客户端长期公钥查信任库——仅 Mutual
/// 记录放行免 PIN 快速通道。签名随 [`HandshakeResponder::with_trust_gate`] 的
/// `fn(&[u8; 32]) -> bool`，每次 accept 现场查库（撤销即时生效）。
fn host_peer_is_mutual(pubkey: &[u8; 32]) -> bool {
    TrustStore::load().is_mutually_trusted(pubkey)
}

/// 主机侧互信落账（v0.4.3）：accept 成功后记录该客户端长期公钥为 Mutual。
/// 客户端名变化（改名）时同步覆盖；写盘失败由调用方提示但不拒会话。
fn host_mark_peer_mutual(pubkey: &[u8; 32], name: &str) -> Result<()> {
    TrustStore::load().mark_mutual(pubkey, name)
}

/// 配对码规范化：trim 后恰为 6 位 ASCII 数字才接受（纯函数，单测覆盖）。
/// 客户端入口校验与主机 set_host_pin 共用同一把尺，杜绝「显示与校验两套标准」。
pub fn normalize_pin6(pin: &str) -> Option<String> {
    let trimmed = pin.trim();
    (trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_digit()))
        .then(|| trimmed.to_string())
}

/// 主机/客户端网络绑定端口。生产与发布构建恒为 `consts::DEFAULT_PORT`（48010，
/// 单端口约定不变）；仅 `cargo test` 且设置 `HT_TEST_PORT` 时改用自定义端口——
/// 本机 48010 被 Sunshine 等占用时，两条 Runtime 集成测试可在空闲端口真实跑通，
/// 不再「跳过即假绿」。测试侧用 PORT_HOOK_LOCK 串行，避免进程级环境变量竞争。
#[cfg(test)]
fn bind_port() -> u16 {
    std::env::var("HT_TEST_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(consts::DEFAULT_PORT)
}

/// 非测试构建：端口永远等于协议约定的 DEFAULT_PORT（内联为零开销常量）。
#[cfg(not(test))]
#[inline]
fn bind_port() -> u16 {
    consts::DEFAULT_PORT
}

/// 客户端输入/凭证/指令/回显通道的**对端端口**（v0.9.7 报障修复）：
/// 0（未指定/缺省）= 回落协议默认端口；静态主机（F-DIS-003）自定义端口
/// 原样透传。历史上这里硬编码默认端口——自定义端口主机的画面虽正常
/// （握手走自定义端口），但键鼠/keepalive/凭证登录/重启指令全部发往无人
/// 监听的 48010：键鼠失效、8s 后被主机存活判定拆断、登录永远等不到回执。
pub(crate) fn session_peer_port(host_port: u16) -> u16 {
    if host_port == 0 {
        bind_port()
    } else {
        host_port
    }
}

/// 主机监听端口（v0.9.7 报障修复）：设备宣告端口（config.port）优先——
/// 对端（发现主机/静态主机/NAT 转发）按宣告端口连接，监听必须同口；
/// 宣告恰为默认端口时保留测试钩子（HT_TEST_PORT）。
pub(crate) fn host_listen_port(device_port: u16) -> u16 {
    if device_port == 0 || device_port == consts::DEFAULT_PORT {
        bind_port()
    } else {
        device_port
    }
}

/// 客户端视频看门狗：区分“从未出首帧”和“播放中断”，避免观看页无限等待。
/// `first_frame_grace` 为首帧宽限（常规 10s；主机桌面不可见的登录窗口放宽，
/// 见 GUIDE_FIRST_FRAME_GRACE）——两者都有界，超限同样拆会话。
fn video_stall_reason(
    started: Instant,
    last_decoded: Option<Instant>,
    now: Instant,
    first_frame_grace: Duration,
) -> Option<String> {
    match last_decoded {
        None if now.duration_since(started) >= first_frame_grace => Some(format!(
            "已连接但 {} 秒未收到可解码的首帧。请查看主机页的采集/编码状态；本次会话已退出，可修复后重连",
            first_frame_grace.as_secs()
        )),
        Some(last) if now.duration_since(last) >= FRAME_GAP_TIMEOUT => {
            Some("视频流已中断超过 12 秒。请检查网络或主机采集状态后重新连接".into())
        }
        _ => None,
    }
}

/// v0.7.1 远程登录卡死修复：凭证登录在途且未超宽限时，视频看门狗暂停拆会话。
/// 主机侧 LogonUserW + tscon 交还控制台期间桌面切换、采集暂停属预期流程，
/// 不应误判为流中断；宽限上限（AUTH_STALL_GRACE）外恢复看门狗常规行为。
fn stall_watchdog_paused(auth_pending: bool, auth_elapsed: Option<Duration>) -> bool {
    auth_pending && auth_elapsed.is_some_and(|e| e < AUTH_STALL_GRACE)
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
    /// Host：当前生效编码器名（R4「当前生效编码器」实况上报；Client 恒空）。
    pub encoder: String,
    /// Host：采集显示器 HDR 桌面实况（R1 P1「HDR 桌面」设置页实况行，
    /// 每秒重探；Client 恒空）。
    pub hdr: String,
}

/// 主机采集/编码设置。整个快照替换，避免分辨率与码率热更新时读到半套参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoSettings {
    pub capture_backend: CaptureBackend,
    /// 主机视频编码器档位（R4）：JpegSw 时主机固定走 CPU 全软链（GPU 管线不适用）。
    pub video_encoder: VideoEncoderChoice,
    /// 主机推流显示模式（R6 P1）：PrimaryOnly 恒推主屏；SecondaryOnly 用 monitor_index。
    pub screen_mode: ScreenMode,
    pub gpu_adapter: u32,
    /// 捕获显示器索引（0 = 第一块，通常为主显示器；CPU/DXGI 输出共用语义）。
    pub monitor_index: u32,
    pub stream_width: u32,
    pub stream_height: u32,
    pub fps: u32,
    pub quality: u8,
    pub bitrate_kbps: u32,
    /// GOP 关键帧间隔（秒）：0 = 每帧 IDR，1（默认）= 约 1 秒，2 = 约 2 秒。
    /// 换算帧数 = 秒 × fps（keyframe_interval_frames）；JPEG 回退不适用。
    pub keyframe_secs: u32,
}

impl Default for VideoSettings {
    fn default() -> Self {
        Self {
            capture_backend: CaptureBackend::Cpu,
            video_encoder: VideoEncoderChoice::Auto,
            screen_mode: ScreenMode::PrimaryOnly,
            gpu_adapter: 0,
            monitor_index: 0,
            // v0.4.0.1：默认流宽 1280 → 0（原生分辨率）。1080p/2K/4K 显示器
            // 不再被统一降采样——糊画面的最大单一根因。
            stream_width: 0,
            stream_height: 0,
            fps: consts::DEFAULT_FPS,
            quality: consts::DEFAULT_JPEG_QUALITY,
            bitrate_kbps: 0,
            keyframe_secs: consts::DEFAULT_KEYFRAME_SECS,
        }
    }
}

impl From<&Config> for VideoSettings {
    fn from(cfg: &Config) -> Self {
        Self {
            capture_backend: cfg.capture_backend,
            video_encoder: cfg.video_encoder,
            screen_mode: cfg.screen_mode,
            gpu_adapter: cfg.gpu_adapter,
            monitor_index: cfg.capture_monitor,
            stream_width: cfg.stream_width,
            stream_height: cfg.stream_height,
            fps: cfg.fps,
            quality: cfg.jpeg_quality,
            bitrate_kbps: cfg.bitrate_kbps,
            keyframe_secs: cfg.keyframe_secs,
        }
    }
}

/// UI 侧发送输入事件的共享句柄。
pub type InputHandle = Arc<Mutex<Option<SecureInputSender>>>;

/// M4-C：客户端发送主机凭证的共享句柄（Client → Host，input_key 域）。
/// 与 InputHandle 同生命周期：握手成功后写入，会话结束/断开后清空。
pub type CredHandle = Arc<Mutex<Option<SecureCredentialSender>>>;

/// M4-E：客户端发送显示模式请求的共享句柄（Client → Host，input_key 域）。
/// 与 CredHandle 同生命周期：握手成功后写入，会话结束/断开后清空。
pub type DisplayHandle = Arc<Mutex<Option<SecureDisplaySender>>>;

/// R3：客户端发送主机指令的共享句柄（Client → Host，input_key 域）。
/// 与 DisplayHandle 同生命周期：握手成功后写入，会话结束/断开后清空。
pub type CommandHandle = Arc<Mutex<Option<SecureCommandSender>>>;

/// 运行时句柄，Drop 时通知所有线程停止。
pub struct Runtime {
    stop: Arc<AtomicBool>,
    handles: Vec<std::thread::JoinHandle<()>>,
    /// Client 握手成功后填入，UI 通过 send_input 发送事件。
    input_handle: InputHandle,
    /// M4-C：Client 握手成功后填入，UI 通过 send_credential 发送主机凭证
    /// （凭证登录；仅在引导卡片可见的会话内有效）。
    cred_handle: CredHandle,
    /// M4-E：Client 握手成功后填入，UI 通过 send_display_mode 切换对方显示模式。
    display_handle: DisplayHandle,
    /// R3：Client 握手成功后填入，UI 通过 send_host_command 发送主机指令。
    command_handle: CommandHandle,
    /// 播放音量（f32 位模式存 AtomicU32，UI 滑块实时更新）。
    audio_volume: Arc<AtomicU32>,
    /// 音频开关（会话中热切换：采集/播放线程按需出声，线程常驻）。
    audio_on: Arc<AtomicBool>,
    /// 客户端输入/心跳目标（握手成功后由线程写入；keepalive 线程读取）。
    input_target: Arc<Mutex<String>>,
    /// 主机视频设置快照；修改后采集循环在当前会话内安全重建。
    video_settings: Arc<Mutex<VideoSettings>>,
    /// 客户端音频起播预填充帧数（10ms/帧），活动会话播放线程每次 tick 读取。
    audio_jitter_frames: Arc<AtomicU32>,
    /// 主机当前生效配对码（v0.4.0「刷新配对码」）：accept 循环每次握手前读取，
    /// UI 刷新/自动轮换写这里——下一个客户端即时用上新码，在途会话不受影响。
    /// 值恒为 6 位数字（normalize_pin6 校验后写入）。
    host_pin: Arc<Mutex<String>>,
    /// v0.7.1 远程登录卡死修复：凭证登录在途标志（Client）。
    /// UI 发送凭证成功即置位；主机回执到达、会话结束或停机时清零。
    /// 置位期间客户端视频看门狗（首帧/间断）暂停拆会话——主机正在
    /// LogonUserW + tscon 切换桌面，采集暂停是预期流程而非故障。
    auth_pending: Arc<AtomicBool>,
}

impl Runtime {
    pub fn new() -> Self {
        Self {
            stop: Arc::new(AtomicBool::new(false)),
            handles: Vec::new(),
            input_handle: Arc::new(Mutex::new(None)),
            cred_handle: Arc::new(Mutex::new(None)),
            display_handle: Arc::new(Mutex::new(None)),
            command_handle: Arc::new(Mutex::new(None)),
            audio_volume: Arc::new(AtomicU32::new(0.8f32.to_bits())),
            audio_on: Arc::new(AtomicBool::new(true)),
            input_target: Arc::new(Mutex::new(format!("127.0.0.1:{}", bind_port()))),
            video_settings: Arc::new(Mutex::new(VideoSettings::default())),
            audio_jitter_frames: Arc::new(AtomicU32::new(3)),
            host_pin: Arc::new(Mutex::new(String::new())),
            auth_pending: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 供 UI 获取输入发送句柄。
    pub fn input_handle(&self) -> InputHandle {
        self.input_handle.clone()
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
        *self.video_settings.lock().unwrap() = settings;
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
        self.host_pin.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// UI 调用：发送一个输入事件（加密回传）。
    pub fn send_input(&self, event: InputEvent, target: &str) -> Result<()> {
        let mut guard = self
            .input_handle
            .lock()
            .map_err(|_| HermitixError::Protocol("输入句柄锁被污染".into()))?;
        match guard.as_mut() {
            Some(sender) => sender.send(&event, target),
            None => Err(HermitixError::Protocol("尚未握手，输入通道不可用".into())),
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
            None => Err(HermitixError::Protocol("尚未握手，输入通道不可用".into())),
        }
    }

    /// M4-C：发送主机凭证（Client → Host，AEAD 加密通道；不落客户端盘）。
    /// UI 在引导卡片点击「发送凭证登录」时调用；凭证经 input_key 域发出，
    /// 主机校验后经 av_key 域回传 `LoginReport`。
    /// v0.7.1 远程登录卡死修复：发送成功即置 auth_pending——主机校验与
    /// tscon 切换桌面期间客户端看门狗不拆会话（宽限上限内）。
    pub fn send_credential(&self, cred: &HostCredential, target: &str) -> Result<()> {
        let mut guard = self
            .cred_handle
            .lock()
            .map_err(|_| HermitixError::Protocol("凭证句柄锁被污染".into()))?;
        match guard.as_mut() {
            Some(sender) => {
                sender.send_credential(cred, target)?;
                self.auth_pending.store(true, Ordering::Relaxed);
                Ok(())
            }
            None => Err(HermitixError::Protocol(
                "会话未建立，凭证通道不可用——请先连接主机".into(),
            )),
        }
    }

    /// v0.7.1：凭证登录是否在途（客户端看门狗抑制与诊断查询用）。
    #[allow(dead_code)]
    pub fn auth_pending(&self) -> bool {
        self.auth_pending.load(Ordering::Relaxed)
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
        *self.video_settings.lock().unwrap() = settings;
        let video_settings = self.video_settings.clone();
        let stop = self.stop.clone();
        let audio_on = self.audio_on.clone();
        audio_on.store(audio_enabled, Ordering::Relaxed);
        let pin = pin.to_string();
        // v0.4.0：初始配对码入库——accept 循环与「刷新配对码」共用这把锁，
        // 保证线程内读到的永远是当前生效码（而非启动时快照）。
        *self.host_pin.lock().unwrap_or_else(|e| e.into_inner()) = pin.clone();
        let host_pin = self.host_pin.clone();
        let tx_cap = tx.clone();
        let stop_cap = stop.clone();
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
                    let listen_port = host_listen_port(device.port);
                    let socket =
                        Arc::new(UdpSocket::bind(format!("0.0.0.0:{listen_port}")).map_err(
                            |e| HermitixError::Network(format!("绑定 {listen_port} 失败: {e}")),
                        )?);
                    tune_udp_buffers(socket.as_ref());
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
                    let _keep_session_awake = if Config::load().keep_display_awake {
                        Some((
                            hermitix_capture::power::DisplayAwake::start(),
                            hermitix_capture::power::ScreenSaverOff::start(),
                        ))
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
                        let responder = HandshakeResponder::with_identity(
                            identity.clone(),
                            &pin_now,
                        )?
                        .with_state_probe(crate::winsession::host_session_state)
                        // 按键映射 P4 组合工具条预提示：ACK 尾字节回报主机输入
                        // 能力位，客户端据此在按钮发出前置灰不支持组合（Nack
                        // 保留为运行期兜底）。
                        .with_input_caps_probe(host_input_caps_bits)
                        .with_trust_gate(host_peer_is_mutual);

                        // 容错 accept：上一会话残留包/配对码错误不计失败，继续等。
                        let (ctx, peer, client_name) = loop {
                            if stop_cap.load(Ordering::Relaxed) {
                                return Ok(());
                            }
                            socket
                                .set_read_timeout(Some(Duration::from_millis(DISPATCH_TIMEOUT_MS)))
                                .map_err(|e| HermitixError::Network(e.to_string()))?;
                            match responder.accept(&socket) {
                                Ok(v) => break v,
                                Err(HermitixError::Protocol(m)) if m.contains("非法 HELLO") => {
                                    continue; // 残留包（旧会话尾巴）
                                }
                                Err(HermitixError::PinMismatch) => {
                                    let _ = tx_cap.send_blocking(UiMessage::Status(
                                        "有客户端配对码错误，已拒绝（继续等待）".into(),
                                    ));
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
                        let _ = tx_cap.send_blocking(UiMessage::Phase(Phase::StreamingHost {
                            client: client_name.clone(),
                        }));

                        // F-LOGIN-UNLOCK R1 保持登录状态：常亮/屏保守卫已在
                        // host 线程启动处按 keep_display_awake 持有（覆盖等连接
                        // 与推流两段），此处不再重复申请——同一线程重复申请
                        // SetThreadExecutionState 只会刷新执行态标志，但屏保
                        // 原值会被第二次读到的「已禁用」态覆盖，退出恢复失效。

                        // 每会话生命周期：session_stop 只结束本会话线程组；
                        // last_seen 由输入线程随当前对端的认证包刷新（含 keepalive）。
                        let session_stop = Arc::new(AtomicBool::new(false));
                        let last_seen = Arc::new(AtomicU64::new(now_millis()));

                        // 输入注入子线程（同一 socket 同一 ctx；顺带维护对端存活时钟）。
                        // v0.7.1 鼠标漂移修复：采集矩形按当前显示模式解析（与捕获
                        // 循环同一裁决 resolve_effective_monitor），副屏采集时鼠标
                        // 落点与推流画面一致。枚举失败 → None（注入退回主显示器）。
                        let inject_rect = {
                            let settings = video_settings.lock().unwrap().clone();
                            let eff = resolve_effective_monitor(&settings, &tx_cap);
                            hermitix_capture::monitor_rect(eff)
                        };
                        let ctx_in = ctx.clone();
                        let stop_in = stop_cap.clone();
                        let sess_in = session_stop.clone();
                        let seen_in = last_seen.clone();
                        let tx_in = tx_cap.clone();
                        let sock_in = socket.clone();
                        let peer_in = peer.clone();
                        let sess_done = session_stop.clone();
                        let it = std::thread::Builder::new()
                            .name("host-input".into())
                            .spawn(move || {
                                let result = run_host_input(
                                    stop_in, sess_in, seen_in, sock_in, ctx_in, &peer_in, &tx_in,
                                    inject_rect,
                                );
                                // 输入通道异常也意味着本会话不可用，主动结束捕获/音频，避免空推 8 秒。
                                sess_done.store(true, Ordering::Relaxed);
                                if let Err(e) = result {
                                    let _ = tx_in.send_blocking(UiMessage::Error(format!(
                                        "输入注入退出: {e}"
                                    )));
                                }
                            })
                            .map_err(|e| HermitixError::Network(e.to_string()))?;

                        // 音频采集子线程（常驻；开关由 Runtime.audio_on 热门控）。
                        let ctx_a = ctx.clone();
                        let stop_a = stop_cap.clone();
                        let sess_a = session_stop.clone();
                        let tx_a = tx_cap.clone();
                        let sock_a = socket.clone();
                        let peer_a = peer.clone();
                        let flag_a = audio_on.clone();
                        let at = std::thread::Builder::new()
                            .name("host-audio".into())
                            .spawn(move || {
                                if let Err(e) = run_host_audio(
                                    stop_a, sess_a, sock_a, &peer_a, ctx_a, &tx_a, flag_a,
                                ) {
                                    let _ = tx_a.send_blocking(UiMessage::AudioStatus(format!(
                                        "音频采集退出: {e}"
                                    )));
                                }
                            })
                            .map_err(|e| HermitixError::Network(e.to_string()))?;

                        let r = run_host_capture(
                            stop_cap.clone(),
                            session_stop.clone(),
                            last_seen.clone(),
                            socket.clone(),
                            &peer,
                            ctx,
                            &tx_cap,
                            video_settings.clone(),
                        );
                        // 无论正常超时还是捕获/网络错误，都先唤醒本 session 的输入与音频线程；
                        // 否则 join 会永久等待，主机无法回到 accept。
                        session_stop.store(true, Ordering::Relaxed);
                        let _ = it.join();
                        let _ = at.join();

                        if stop_cap.load(Ordering::Relaxed) {
                            return Ok(());
                        }
                        if let Err(e) = r {
                            let _ = tx_cap.send_blocking(UiMessage::Error(format!(
                                "会话异常结束（{e}）——等待下一个客户端连接…"
                            )));
                        } else {
                            let _ = tx_cap.send_blocking(UiMessage::Status(
                                "客户端断开，会话结束——等待下一个客户端连接…".into(),
                            ));
                        }
                        let _ = tx_cap.send_blocking(UiMessage::Phase(Phase::HostWaiting));
                    }
                })();
                if let Err(e) = result {
                    let _ = tx_cap.send_blocking(UiMessage::Error(format!("Host 线程退出: {e}")));
                }
            })
            .map_err(|e| HermitixError::Network(e.to_string()))?;
        self.handles.push(h);
        Ok(())
    }

    /// 启动真实 Client：单端口握手 + 信任校验 + 接收显示 + 输入发送器 + 音频播放。
    /// `audio_enabled` 控制握手成功后是否创建音频抖动缓冲并派生播放线程。
    /// `host_port`：目标主机握手端口——0 = 协议默认端口（bind_port）；
    /// 静态主机（F-DIS-003）允许自定义端口，发现主机恒传其 mDNS 报文端口。
    // 线程管线参数直传：拆参数结构体会拉长全部调用点且无行为收益，按管线惯例放行。
    #[allow(clippy::too_many_arguments)]
    pub fn start_client(
        &mut self,
        tx: async_channel::Sender<UiMessage>,
        host_addr: &str,
        host_port: u16,
        host_name: &str,
        pin: &str,
        audio_enabled: bool,
        device_name: &str,
        jitter_ms: u32,
    ) -> Result<()> {
        let device_name = device_name.to_string();
        self.set_audio_jitter_ms(jitter_ms);
        let jitter_frames = self.audio_jitter_frames.load(Ordering::Relaxed) as usize;
        let audio_jitter_frames = self.audio_jitter_frames.clone();
        let stop = self.stop.clone();
        let tx_recv = tx.clone();
        let host = host_addr.to_string();
        let name = host_name.to_string();
        // 配对码规范化与 UI 入口同一把尺（normalize_pin6）：非法码不进握手，
        // 由 UI 提前拦截（这里兜底，防未来别的调用点绕过 UI 校验）。
        // v0.7.1 设备管理报障修复：互信设备免配对码直连——本机信任库有与该
        // 主机同名 Mutual 记录（want_fast，与线程内同一判据）时空 PIN 放行：
        // fast_path 下 session 层不使用 PIN（权威判定在主机侧按长期公钥查库）。
        // 非互信主机仍强制 6 位，行为不变。
        let want_fast = TrustStore::load().has_mutual_named(&name);
        let pin = if pin.trim().is_empty() && want_fast {
            String::new()
        } else {
            normalize_pin6(pin)
                .ok_or_else(|| HermitixError::Protocol("配对码必须是 6 位数字".into()))?
        };
let input_handle = self.input_handle.clone();
    let cred_handle = self.cred_handle.clone();
    let display_handle = self.display_handle.clone();
    let command_handle = self.command_handle.clone();
    // v0.7.1 远程登录卡死修复：凭证在途标志与客户端线程共享（发送置位于
    // Runtime::send_credential，回执/停机会话内清零）。
    let auth_pending_flag = self.auth_pending.clone();
    let input_target_for_client = self.input_target.clone();
        let audio_volume = self.audio_volume.clone();
        let audio_on = self.audio_on.clone();
        audio_on.store(audio_enabled, Ordering::Relaxed);
        let h =
            std::thread::Builder::new()
                .name("client-recv".into())
                .spawn(move || {
                    // v0.7.1 画面卡顿修复：客户端收帧/解码线程高于正常优先——
                    // 与 GTK 主线程（帧上传 + 输入发送）竞争时保帧到达节奏。
                    raise_thread_priority(ThreadPriority::Media);
                    // 初始连接自动重试（≤3 次，退避 1.5s×次数）：网络抖动容错。
                    // 确定性错误（配对码不一致/参数非法/指纹变更）不重试——重试不会变好。
                    // 已观看（Phase::Watching）会话断线后自动重连（下方会话循环）：
                    // 客户端退避重新握手，主机侧 8s 存活判定结束旧会话后回到
                    // accept 循环免重启接受新握手（v0.2.4 起闭环，全链已实现）。
                    // 握手目标（含端口）：连接状态展示与重连目标共用一份，避免
                    // connect_once 内部闭包作用域遮挡。host_port=0 → 协议默认端口。
                    let port = session_peer_port(host_port);
                    let hs_target = format!("{}:{}", host, port);
                    let connect_once = |tx: &async_channel::Sender<UiMessage>| -> Result<(UdpSocket, SessionContext, HostSessionState, u8)> {
                        // 同机回环目标（同机双实例 / 集成测试 / 本机自连）不能用
                        // bind_preferred 抢主机同端口：抢到后 HELLO 环回给自己，
                        // 被判「非法握手响应」（v0.4.7 实测复现）。跨机目标保留
                        // 首选端口（NAT 对称性收益），回环一律临时端口。
                        let socket = if is_loopback_host(&host) {
                            UdpSocket::bind("0.0.0.0:0").map_err(|e| {
                                HermitixError::Network(format!("绑定客户端临时端口失败: {e}"))
                            })?
                        } else {
                            bind_preferred("0.0.0.0", bind_port())?
                        };
                        tune_udp_buffers(&socket);
                        // v0.4.3 互信机制：本端长期身份（identity.key 落盘，重启不换密钥）。
                        // 仅当本机信任库里有与该主机同名的 Mutual 记录才申请免 PIN
                        // 快速通道（名称仅 UX 判据；权威判定在主机侧按长期公钥查库）。
                        let want_fast = TrustStore::load().has_mutual_named(&name);
                        let initiator = HandshakeInitiator::with_identity(
                            DeviceIdentity::load_or_create()?,
                            &pin,
                        )?
                        .with_trust_fast(want_fast)
                        // R1 HDR（v0.7 P2-C）：本机具备 HEVC Main10 同步解码
                        // （P010 输出 + PQ→SDR 呈现链）才上报能力位——主机五条件
                        // 发送门据此开 HDR 链；无解码器不上报，主机维持全 H.264
                        // SDR 链，行为与 v0.6 一致。旧主机忽略该尾字节。
                        .with_client_caps(if hermitix_media::hevc_decode_available() {
                            HELLO_CAP_FLAG_HEVC
                        } else {
                            0
                        });
                        let _ = tx.send_blocking(UiMessage::Phase(Phase::Connecting {
                            target: hs_target.clone(),
                        }));
                        // M4-A（v0.3.6）：握手同时取主机回报的会话状态。
                        let outcome = match initiator.handshake_full(&socket, &hs_target, &device_name)
                        {
                            Ok(o) => o,
                            // 申请了快速通道却被主机拒绝、随后 PIN 也不匹配：对端
                            // 撤销互信或配对码已轮换——给「重新配对」的明确指引，
                            // 而非歧义的「配对码不匹配」。
                            Err(HermitixError::PinMismatch) if want_fast => {
                                return Err(HermitixError::TrustRevoked(
                                    "对方已取消互信或配对码已更新，请让主机重新分享配对码后重新配对"
                                        .into(),
                                ));
                            }
                            Err(e) => return Err(e),
                        };
                        let (ctx, host_state) = (outcome.ctx, outcome.host_state);
                        let host_input_caps = outcome.host_input_caps;
                        // 主机桌面不可见（RDP 占用/锁屏安全桌面/未知）时立即上报，
                        // UI 弹 M4-B 引导卡片——先于任何纯色帧判定（首帧要等数秒）。
                        let _ = tx.send_blocking(UiMessage::HostState(host_state));
                        // 按键映射 P4：主机输入能力位（ACK 尾字节）同步上报，
                        // UI 据此预置组合工具条（Win 系组合置灰 + 入口拒绝）。
                        let _ = tx.send_blocking(UiMessage::HostInputCaps(host_input_caps));

                        // 互信账本（v0.4.3，替代旧 TOFU trust()）：
                        // New 首配 → mark_mutual；Trusted+快速通道 → touch_verified；
                        // Trusted+PIN 复核 → mark_mutual（幂等）。
                        let mut store = TrustStore::load();
                        let fp = TrustStore::fingerprint(&ctx.peer_pubkey);
                        match store.check(&ctx.peer_pubkey) {
                            TrustCheck::New => {
                                store.mark_mutual(&ctx.peer_pubkey, &name)?;
                                let _ = tx.send_blocking(UiMessage::Status(format!(
                                    "首次连接，已与 {name} 建立互信，后续重连免配对码"
                                )));
                            }
                            TrustCheck::Trusted if outcome.fast_path => {
                                store.touch_verified(&ctx.peer_pubkey)?;
                                let _ = tx.send_blocking(UiMessage::Status(format!(
                                    "互信设备 {name} 直连成功（免配对码）"
                                )));
                            }
                            TrustCheck::Trusted => {
                                store.mark_mutual(&ctx.peer_pubkey, &name)?;
                                let _ = tx.send_blocking(UiMessage::Status(format!(
                                    "已互信设备 {name}（指纹 {}），配对校验通过",
                                    &fp[..8]
                                )));
                            }
                        }
                        Ok((socket, ctx, host_state, host_input_caps))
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
                                let _ = tx_recv.send_blocking(UiMessage::Status(format!(
                                    "第 {attempt} 次连接失败（{e}）；1.5 秒后自动重试…"
                                )));
                                std::thread::sleep(Duration::from_millis(
                                    1500 * u64::from(attempt),
                                ));
                            }
                        }
                    };

                    // 单次会话体（循环复用）：握手产物 → 输入/音频/keepalive → 视频分发。
                    // `ever_watched` 在 Phase::Watching 后置 true，用于区分
                    // 「黑屏中失败」与「已观看后断线」的重连语义。
                    let run_session =
                        |established: Result<(UdpSocket, SessionContext, HostSessionState, u8)>,
                         ever_watched: &mut bool|
                         -> Result<()> {
                            let (socket, ctx, host_state, _host_input_caps) = established?;
                        // v0.7.1 远程登录卡死修复：主机桌面不可见（RDP 占用/
                        // 锁屏/未知）时，用户需在引导卡内完成凭证登录后画面才恢复
                        // ——首帧宽限放宽（有界），避免登录完成前会话就被拆掉。
                        let host_guidance = host_state.needs_guidance();
                        let _ = tx_recv.send_blocking(UiMessage::Secured(format!(
                            "已连接 {host}，会话 {}",
                            hex4(ctx.session_id)
                        )));
                        // M4-A/v0.3.6：主机会话状态先落一行日志（诊断可查），
                        // 引导卡片本身由 connect_once 发出的 HostState 驱动。
                        if host_state.needs_guidance() {
                            let _ = tx_recv.send_blocking(UiMessage::Status(format!(
                                "主机会话状态：{}",
                                host_state.reason()
                            )));
                        }

                        // 输入发送器（目标 = host 的会话端口，与视频同一端口，共享同一 socket）。
                        let sock = Arc::new(socket);
                        let sender = SecureInputSender::shared(sock.clone(), ctx.clone());
                        *input_handle.lock().unwrap() = Some(sender);
                        // M4-C：凭证登录发送器（Client → Host，input_key 域）。
                        // 引导卡片内输入的主机账号口令经此加密发出，不落盘。
                        *cred_handle.lock().unwrap() =
                            Some(SecureCredentialSender::shared(
                                sock.clone(),
                                ctx.clone(),
                                CredFlow::Credential,
                            ));
                        // M4-E：显示模式切换发送器（Client → Host，input_key 域）。
                        // 观看页选择「复制/仅第二屏幕/扩展/仅电脑屏幕」时经此加密发出。
                        *display_handle.lock().unwrap() =
                            Some(SecureDisplaySender::shared(
                                sock.clone(),
                                ctx.clone(),
                                DisplayFlow::Mode,
                            ));
                        // R3：主机指令发送器（Client → Host，input_key 域）。
                        *command_handle.lock().unwrap() =
                            Some(SecureCommandSender::shared(
                                sock.clone(),
                                ctx.clone(),
                                CommandFlow::Command,
                            ));
                        // 输入/凭证/指令/回执通道的对端地址 = 本次握手的
                        // 真实端口（静态主机可自定义端口，F-DIS-003）——
                        // 不得回退默认端口：那会让自定义端口主机的输入、keepalive
                        // 与凭证登录包全部发往无人监听的端口（v0.9.7 报障：
                        // 画面正常但键鼠失效、数秒后断、登录永远等不到回执）。
                        *input_target_for_client.lock().unwrap() =
                            format!("{}:{}", host, port);
                        let _ = tx_recv.send_blocking(UiMessage::Status(format!(
                            "输入回传已就绪 → {host}:{port}"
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
                            let jitter_frames_a = audio_jitter_frames.clone();
                            let at = std::thread::Builder::new()
                                .name("client-audio".into())
                                .spawn(move || {
                                    if let Err(e) = run_client_audio(
                                        stop_a,
                                        done_a,
                                        jitter_a,
                                        vol_a,
                                        &tx_a,
                                        flag_a,
                                        jitter_frames_a,
                                    ) {
                                        let _ = tx_a.send_blocking(UiMessage::AudioStatus(
                                            format!("音频播放退出: {e}"),
                                        ));
                                    }
                                })
                                .map_err(|e| HermitixError::Network(e.to_string()))?;
                            audio_handles.push(at);
                        }
                        let _ = tx_recv.send_blocking(UiMessage::Phase(Phase::Watching));
                        *ever_watched = true;

                        // keepalive 心跳线程：每 2s 经同一加密输入通道发 Keepalive，
                        // 供主机做对端存活检测（超过 8s 无认证输入包 → 会话结束、回到 accept）。
                        {
                            let stop_k = stop.clone();
                            let done_k = session_done.clone();
                            let ih = input_handle.clone();
                            let target_k = input_target_for_client.clone();
                            let kt = std::thread::Builder::new()
                                .name("client-keepalive".into())
                                .spawn(move || {
                                    loop {
                                        if stop_k.load(Ordering::Relaxed)
                                            || done_k.load(Ordering::Relaxed)
                                        {
                                            break;
                                        }
                                        std::thread::sleep(Duration::from_millis(2000));
                                        if stop_k.load(Ordering::Relaxed)
                                            || done_k.load(Ordering::Relaxed)
                                        {
                                            break;
                                        }
                                        let target = target_k.lock().unwrap().clone();
                                        if let Ok(mut guard) = ih.lock() {
                                            if let Some(sender) = guard.as_mut() {
                                                let _ = sender.send(
                                                    &hermitix_core::InputEvent::Keepalive,
                                                    &target,
                                                );
                                            } else {
                                                break;
                                            }
                                        }
                                    }
                                })
                                .map_err(|e| HermitixError::Network(e.to_string()))?;
                            keepalive_handles.push(kt);
                        }

                        let r = run_client_frames(
                            stop.clone(),
                            sock,
                            ctx,
                            &tx_recv,
                            Some((jitter, audio_on_flag)),
                            // R4：解码器档位随会话启动读取一次（会话内改设置下次连接生效）。
                            Config::load().video_decoder,
                            // v0.7.1 远程登录卡死修复：凭证在途看门狗抑制 +
                            // 主机桌面不可见首帧宽限（均有界）。
                            auth_pending_flag.clone(),
                            host_guidance,
                        );
                        session_done.store(true, Ordering::Relaxed);
                        for at in audio_handles {
                            let _ = at.join();
                        }
                        for kt in keepalive_handles {
                            let _ = kt.join();
                        }
                        // v0.7.1：会话结束即清算在途登录标志——下一次重连
                        // （含看门狗宽限语义）从干净态起算。
                        auth_pending_flag.store(false, Ordering::Relaxed);
                        r
                    };

                    // 会话循环：初次连接成功后进入。已观看（Phase::Watching）的会话
                    // 因网络中断结束时自动重新握手续看——退避 1s 起翻倍、8s 封顶，
                    // 仅手动断开（stop）或确定性错误（配对码/指纹/协议）能终止。
                    // 首帧都未看到时的失败保持一次性语义：直接上报 Failed，不在
                    // 黑屏观看页反复重连（初期连接本身已有 ≤3 次重试）。
                    let mut first_connect = Some(established);
                    let mut ever_watched = false;
                    let mut reconnect_attempt = 0u32;
                    let outcome = loop {
                        if stop.load(Ordering::Relaxed) {
                            return;
                        }
                        let connect_result = match first_connect.take() {
                            Some(r) => r,
                            None => {
                                reconnect_attempt += 1;
                                let backoff = reconnect_backoff(reconnect_attempt);
                                let _ = tx_recv.send_blocking(UiMessage::Phase(
                                    Phase::Reconnecting {
                                        target: hs_target.clone(),
                                        attempt: reconnect_attempt,
                                    },
                                ));
                                // 分段睡眠：手动断开（stop）后最多 100ms 内退出。
                                let mut slept = Duration::ZERO;
                                while slept < backoff && !stop.load(Ordering::Relaxed) {
                                    let step =
                                        Duration::from_millis(100).min(backoff - slept);
                                    std::thread::sleep(step);
                                    slept += step;
                                }
                                connect_once(&tx_recv)
                            }
                        };
                        let result = match connect_result {
                            Ok(v) => {
                                // 重连成功即复位退避序列：下一次断线从 1s 重新起算，
                                // 不继承上次重连的退避进度（否则长期会话后每次断线
                                // 都顶格 8s 起步，恢复体验差）。
                                reconnect_attempt = 0;
                                v
                            }
                            Err(e) => {
                                if stop.load(Ordering::Relaxed) {
                                    return;
                                }
                                if is_permanent_error(&e) || !ever_watched {
                                    // 确定性错误 / 首帧前失败：不自动重连。
                                    break Err(e);
                                }
                                let _ = tx_recv.send_blocking(UiMessage::Status(format!(
                                    "重连失败（{e}）；{} 秒后自动重试…",
                                    reconnect_backoff(reconnect_attempt).as_secs()
                                )));
                                continue;
                            }
                        };
                        let r = run_session(Ok(result), &mut ever_watched);
                        // 会话线程已结束：立即释放输入句柄（keepalive 线程据此退出），
                        // 每轮重连都会重建输入发送器/音频线程/抖动缓冲。
                        *input_handle.lock().unwrap() = None;
                        // M4-C：凭证句柄同步释放——断开后引导卡片随之隐藏，
                        // 残留句柄不可再发（发送报「会话未建立」）。
                        *cred_handle.lock().unwrap() = None;
                        // M4-E：显示模式句柄同步释放；重连后重建（主机回报新拓扑）。
                        *display_handle.lock().unwrap() = None;
                        // R3：主机指令句柄同步释放；重连后重建。
                        *command_handle.lock().unwrap() = None;
                        if let Err(ref e) = r {
                            if stop.load(Ordering::Relaxed) {
                                return;
                            }
                            if is_permanent_error(e) {
                                break r;
                            }
                        }
                        if !ever_watched {
                            // 一次都没看到画面：保持原语义，直接失败。
                            break r;
                        }
                        // 已观看会话断线：回到循环顶部自动重连。
                    };
                    if let Err(e) = outcome {
                        let (kind, msg) = classify_failure(&e);
                        let _ = tx_recv.send_blocking(UiMessage::Failed(kind, msg));
                    }
                })
                .map_err(|e| HermitixError::Network(e.to_string()))?;

        self.handles.push(h);
        Ok(())
    }

    /// 停止所有线程。
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        *self.input_handle.lock().unwrap() = None;
        *self.cred_handle.lock().unwrap() = None;
        *self.display_handle.lock().unwrap() = None;
        // R3：主机指令句柄同步释放。
        *self.command_handle.lock().unwrap() = None;
        // v0.7.1 远程登录卡死修复：停机即清算在途凭证登录（重连从干净态起算）。
        self.auth_pending.store(false, Ordering::Relaxed);
        // v0.4.0：配对码随会话清空（下次启动必是新码，绝不复用旧码）。
        self.host_pin
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        for h in self.handles.drain(..) {
            let _ = h.join();
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 扩大 UDP 内核队列，降低一帧几十个分片突发到达时的接收溢出概率。
/// 设置失败只记录日志，不阻止在受限平台/沙箱中继续建立会话。
fn tune_udp_buffers(socket: &UdpSocket) {
    const BUFFER_SIZE: usize = 4 * 1024 * 1024;
    let socket = socket2::SockRef::from(socket);
    if let Err(e) = socket.set_recv_buffer_size(BUFFER_SIZE) {
        tracing::warn!("设置 UDP 接收缓冲失败: {e}");
    }
    if let Err(e) = socket.set_send_buffer_size(BUFFER_SIZE) {
        tracing::warn!("设置 UDP 发送缓冲失败: {e}");
    }
}

/// 单端口绑定：优先固定端口（对外可发现/可连），被占用则回退临时端口。
/// 回环演示中 Client 与 Host 同机，Host 已占 48010，Client 自动走临时端口。
fn bind_preferred(ip: &str, port: u16) -> Result<UdpSocket> {
    UdpSocket::bind(format!("{ip}:{port}"))
        .or_else(|_| UdpSocket::bind(format!("{ip}:0")))
        .map_err(|e| HermitixError::Network(format!("绑定 {ip}:{port} 失败: {e}")))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptureFlow {
    /// 停止或本客户端会话结束。
    Stop,
    /// 设置快照变化，只重建采集/编码，不拆除输入、音频和网络会话。
    Reconfigure,
}

fn settings_changed(shared: &Arc<Mutex<VideoSettings>>, applied: &VideoSettings) -> bool {
    shared
        .lock()
        .map(|current| *current != *applied)
        .unwrap_or(true)
}

/// GOP 关键帧间隔（秒）→ 帧数：0 秒 = 每帧 IDR（1 帧），否则 秒 × fps。
/// 供 H.264 编码器按秒配置在任意帧率下都得到约 N 秒的 GOP。
pub fn keyframe_interval_frames(keyframe_secs: u32, fps: u32) -> u64 {
    if keyframe_secs == 0 {
        1
    } else {
        (keyframe_secs as u64)
            .saturating_mul(fps.max(1) as u64)
            .max(1)
    }
}

/// GPU 失败分类（异常回退治理的核心）：区分「环境性失败」（会话/驱动层面，
/// 可自动恢复）与「永久失败」（配置/硬件层面，需人工介入）。
///
/// 依据：windows HRESULT Display 文本（形如「拒绝访问。(0x80070005)」）+
/// 本项目自身的错误包装文案。分类纯函数，单测全量覆盖。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuFailure {
    /// RDP/锁屏/安全桌面/驱动重置(TDR)——CPU 兜底 + 后台定时重试 GPU。
    Environmental(String),
    /// 枚举失败/设备不支持/其他——CPU 兜底，本会话不自动重试。
    Permanent(String),
}

/// 把一条采集错误分类为环境性/永久失败。
pub fn classify_gpu_failure(err: &HermitixError) -> GpuFailure {
    let msg = err.to_string();
    // RDP / 锁屏 / 安全桌面(UAC)：桌面复制与截屏同时被拒的典型特征（现场同源）。
    if msg.contains("拒绝访问") || msg.contains("0x80070005") {
        return GpuFailure::Environmental(
            "RDP 远程会话/锁屏/安全桌面(UAC)下桌面复制被拒——回到本地控制台会话即恢复".into(),
        );
    }
    // 显卡驱动 TDR 重置/设备移除：驱动恢复后本会话仍可重建管线。
    if msg.contains("设备移除")
        || msg.contains("0x887A0005")
        || msg.contains("正在重置")
        || msg.contains("设备重置")
        || msg.contains("0x887A0007")
    {
        return GpuFailure::Environmental(
            "显卡驱动重置(TDR)/设备移除——驱动恢复后自动切回 GPU".into(),
        );
    }
    // DXGI DuplicateOutput 初始化「灾难性故障」(0x8000FFFF)：远程会话现场实测
    // （RDP 下适配器不可桌面复制即此形态）。同为环境性：回本地控制台即恢复。
    if msg.contains("灾难性故障") || msg.contains("0x8000FFFF") || msg.contains("0x8000ffff") {
        return GpuFailure::Environmental(
            "DXGI 桌面复制在远程会话/驱动异常下初始化失败——回到本地控制台会话即恢复".into(),
        );
    }
    // 其余（枚举适配器/D3D11 设备创建失败、未知错误）视为永久。
    GpuFailure::Permanent(
        "非环境性失败——请检查设置页「显卡」选择与驱动，或改用 CPU 后端".into(),
    )
}

/// 失败 → (状态栏文案, 是否后台自动重试 GPU)。
fn describe_gpu_failure(e: &HermitixError) -> (String, bool) {
    match classify_gpu_failure(e) {
        GpuFailure::Environmental(why) => (
            format!(
                "GPU 环境性失败（{e}；{why}；当前会话：{}）——CPU 推流中，后台自动重试 GPU",
                crate::winsession::session_kind()
            ),
            true,
        ),
        GpuFailure::Permanent(why) => (
            format!(
                "GPU 管线不可用（{e}；{why}）——回退 CPU 路径；本会话不自动重试（保存设置或重启可重试）"
            ),
            false,
        ),
    }
}

/// GPU 管线初始化工厂（run_host_capture 与 CPU 路径的重试探测共用）。
/// v0.3.3 适配器裁决（`gpu_adapter_plan`）：用户所选（须有桌面输出且非
/// 虚拟显示驱动嫌疑）→ 主屏所属真实显卡 → 其余候选按序改试。修复现场
/// 「GPU 捕获命中虚拟显示适配器（向日葵 IDD 等）导致本机预览/推流均为
/// 纯色」：命中无桌面输出**或名称命中虚拟显示驱动**的适配器时自动改走
/// 主屏显卡并播报，而不是把无效帧原样推给客户端。
/// v0.3.3 试采验证（确保选中"正确"的 GPU，而非只靠启发式）：
/// 每个候选适配器组装管线后先做短序列试采（见 `verify_gpu_adapter`），
/// 试采全纯色的适配器即验证失败、不再推流，改试下一个候选；`demoted`
/// 为本会话内已验证失败的适配器禁选表（启动试采失败 + 运行期 8s 连续
/// 纯色改选时写入）。全部候选失败返回 Err，由上层 classify_gpu_failure
/// 分类处置（最终回退 CPU）。
#[cfg(windows)]
fn start_gpu_pipe(
    settings: &VideoSettings,
    demoted: &[u32],
    effective_monitor: u32,
    // R1 v0.7 HDR 管线裁决输入：对端 HEVC 能力位与协议 v2 协商结果
    // （客户端 v0.7 以下恒 false，主机侧全 H.264 SDR 链）。
    peer_supports_hevc: bool,
    protocol_v2: bool,
) -> Result<HostGpu> {
    let adapters = hermitix_capture::dxgi::enumerate_adapters();
    let plan = hermitix_capture::dxgi::gpu_adapter_plan(&adapters, settings.gpu_adapter);
    if let (Some(from), Some(reason)) = (plan.switched_from, plan.switch_reason.as_deref()) {
        let to = plan.candidates.first().copied().unwrap_or(0);
        tracing::info!(
            "GPU 适配器自动切换: 设置所选 #{from} → #{to}（{reason}）——虚拟显示驱动命中是推流纯色的常见根因"
        );
    }
    if !demoted.is_empty() {
        tracing::info!("GPU 适配器禁选表（本会话已验证失败，不再尝试）: {demoted:?}");
    }
    let mut last_err: Option<HermitixError> = None;
    // 禁选过滤：禁选表命中即跳过（启发式之外的第二道闸——试采证据）。
    let candidates: Vec<u32> = plan
        .candidates
        .iter()
        .copied()
        .filter(|a| !demoted.contains(a))
        .collect();
    for (position, adapter) in candidates.iter().enumerate() {
        // 输出索引：仅用户显式所选且未切换时沿用设置里的显示器索引（附 0 兜底）；
        // 自动切换/改试的适配器无法保证该索引语义，用 0（其主输出）。
        let outputs: Vec<u32> = if position == 0 && plan.switched_from.is_none() {
            // R6 P1：用解析后的推流源（effective_monitor，随显示模式解析）。
            let mut v = vec![effective_monitor, 0];
            v.dedup();
            v
        } else {
            vec![0]
        };
        let switch_note = (*adapter != settings.gpu_adapter).then(|| {
            let note = plan.switch_reason.as_deref().unwrap_or("初始化失败");
            let demotion_note = if demoted.contains(adapter) {
                format!("（#{adapter} 已因试采纯色被禁选）")
            } else {
                String::new()
            };
            format!(
                "设置所选显卡 #{} 未能启用（{}）{}，本次自动改用显卡 #{}",
                settings.gpu_adapter, note, demotion_note, adapter
            )
        });
        for output_index in outputs {
            match try_gpu_pipe(
                settings,
                *adapter,
                output_index,
                switch_note.clone(),
                effective_monitor,
                peer_supports_hevc,
                protocol_v2,
            ) {
                Ok(pipe) => return Ok(pipe),
                Err(e) => {
                    tracing::debug!("GPU 管线初始化失败: 适配器 {adapter} 输出 {output_index}: {e}");
                    last_err = Some(e);
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| {
        if demoted.is_empty() {
            HermitixError::Capture("GPU 适配器候选列表为空（enumerate_adapters 无结果）".into())
        } else {
            HermitixError::Capture(format!(
                "GPU 适配器候选全部被禁选（本会话试采验证失败: {demoted:?}）或初始化失败"
            ))
        }
    }))
}

/// 启动试采结论（纯判定，单测覆盖——不依赖真实 DXGI 环境）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuProbeVerdict {
    /// 至少一帧非纯色：该适配器桌面复制可用，验证通过。
    Pass,
    /// 全部试采无帧（桌面完全静止）：中性——静止证明不了坏，放行上线，
    /// 由运行期周期质检兜底（纯色持续再改选）。
    Neutral,
    /// 全部试采帧均为纯色（无错误码失效形态）：该适配器验证失败。
    Uniform,
}

/// 试采序列判定（纯函数）：任一帧非纯色 → Pass；出现任一纯色帧（哪怕其余
/// 无帧）→ Uniform（纯色即坏，静止只是"无新帧"而非坏帧）；全部无帧 → Neutral。
pub fn probe_verdict(samples: &[Option<bool>]) -> GpuProbeVerdict {
    if samples.is_empty() {
        return GpuProbeVerdict::Neutral;
    }
    if samples.contains(&Some(false)) {
        return GpuProbeVerdict::Pass;
    }
    if samples.contains(&Some(true)) {
        return GpuProbeVerdict::Uniform;
    }
    GpuProbeVerdict::Neutral
}

/// 启动试采验证：管线组装后即时短序列试采，确保"选中的 GPU 真的产出真实
/// 桌面画面"，而不是只靠适配器属性启发式。6 帧 × (≤100ms 帧超时) ≈ 0.6s 封顶。
#[cfg(windows)]
fn verify_gpu_adapter(dx: &mut DxgiCapturer) -> GpuProbeVerdict {
    const PROBE_FRAMES: usize = 6;
    let mut samples: Vec<Option<bool>> = Vec::with_capacity(PROBE_FRAMES);
    for _ in 0..PROBE_FRAMES {
        let sample = match dx.capture_bgra() {
            Ok(Some(bgra)) => Some(frame_is_uniform(&bgra)),
            Ok(None) => None, // 桌面静止（无新帧）
            Err(_) => None,   // 瞬时失败不判定坏（周期质检兜底）
        };
        samples.push(sample);
        dx.release_frame();
        // 拿到非纯色帧即可提前收场（无需等满 6 帧）。
        if sample == Some(false) {
            break;
        }
    }
    probe_verdict(&samples)
}

/// HDR 管线裁决（纯函数，单测覆盖——判定逻辑不依赖真实 DXGI/MFT 环境）：
/// 五条全满足才启用 HEVC Main10 HDR 链，缺一回落 H.264 SDR（现状行为）。
/// 1. `desktop_hdr`：桌面当前处于 HDR 模式（DXGI ColorSpace=G2084 PQ BT.2020）；
/// 2. `peer_supports_hevc`：对端在 HELLO 上报了 HEVC 能力位（v0.7+ 客户端）；
/// 3. `protocol_v2`：握手协议版本协商到 v2（FrameMeta 尾随段/新 kind 的载体）；
/// 4. 编码档位为「自动」：显式 H264Hw/JpegSw 是用户的 8bit 选择，必须尊重；
/// 5. `hevc_available`：本机 MF 枚举到 HEVC Main10 编码器（能力探测）。
///
/// FrameMeta 尾随段附加裁决（纯函数，单测覆盖——R6 P2 v0.11）：HDR 链
/// （色彩元数据）或复制模式（mirror 标记）任一开启即附加；两者皆无时载荷
/// 保持纯 `tag_payload` 形态（旧端零感知、默认场景零开销）。
pub fn needs_frame_meta(hdr: bool, mirror: bool) -> bool {
    hdr || mirror
}

pub fn hdr_pipeline_enabled(
    desktop_hdr: bool,
    peer_supports_hevc: bool,
    protocol_v2: bool,
    encoder_choice: VideoEncoderChoice,
    hevc_available: bool,
) -> bool {
    desktop_hdr
        && peer_supports_hevc
        && protocol_v2
        && hevc_available
        && matches!(encoder_choice, VideoEncoderChoice::Auto)
}

/// 构建 H.264 SDR 编码器实例（失败重试需要全新实例）。
#[cfg(windows)]
fn build_h264_encoder(settings: &VideoSettings) -> Result<H264Encoder> {
    let mut encoder = H264Encoder::new(settings.quality)?;
    encoder.set_fps(settings.fps);
    encoder.set_bitrate_kbps(settings.bitrate_kbps);
    encoder.set_keyframe_interval(keyframe_interval_frames(
        settings.keyframe_secs,
        settings.fps,
    ));
    Ok(encoder)
}

/// 构建 HEVC Main10 HDR 编码器实例（R1 v0.7，异步 MFT 驱动）。
#[cfg(windows)]
fn build_hevc_encoder(settings: &VideoSettings) -> Result<HevcMain10Encoder> {
    let mut encoder = HevcMain10Encoder::new(settings.quality)?;
    encoder.set_fps(settings.fps);
    encoder.set_bitrate_kbps(settings.bitrate_kbps);
    encoder.set_keyframe_interval(keyframe_interval_frames(
        settings.keyframe_secs,
        settings.fps,
    ));
    Ok(encoder)
}

/// 单次 GPU 管线组装尝试（自建编码器——失败重试需要全新实例）。
/// R1 v0.7：HDR 桌面 + 对端能力齐备时优先 HEVC Main10 链；HDR 链任何一级
/// 失败（编码器不可用/VP 不支持 P010/试采帧格式不符）都自动回落 SDR
/// H.264 链重试一次，再失败才判定该适配器不可用（交回上层换候选/CPU）。
#[cfg(windows)]
fn try_gpu_pipe(
    settings: &VideoSettings,
    adapter_index: u32,
    output_index: u32,
    switch_note: Option<String>,
    effective_monitor: u32,
    peer_supports_hevc: bool,
    protocol_v2: bool,
) -> Result<HostGpu> {
    let hdr = hdr_pipeline_enabled(
        hermitix_capture::dxgi::output_hdr_active(adapter_index, output_index),
        peer_supports_hevc,
        protocol_v2,
        settings.video_encoder,
        hermitix_media::mf::hevc_main10_available(),
    );
    if hdr {
        // Ok(None) = HDR 协商未落实到 R10 帧（桌面实际非 HDR），已记日志；
        // Err = HDR 链初始化失败，同样回落——都不阻断 SDR 重试。
        if let Ok(Some(pipe)) = build_and_verify_pipe(
            settings,
            adapter_index,
            output_index,
            switch_note.clone(),
            effective_monitor,
            true,
            protocol_v2,
        ) {
            return Ok(pipe);
        }
        tracing::warn!(
            "HDR 管线（HEVC Main10）不可用，本会话回落 SDR H.264 链（显卡 #{adapter_index} 输出 {output_index}）"
        );
    }
    build_and_verify_pipe(
        settings,
        adapter_index,
        output_index,
        switch_note,
        effective_monitor,
        false,
        protocol_v2,
    )
    .map(|pipe| pipe.expect("SDR 路径不会触发 HDR 格式回落"))
}

/// 组装 + 启动试采验证；`use_hdr` 时验证帧格式确为 R10G10B10A2，
/// 否则 Ok(None) 让上层回落 SDR（防「探测说 HDR 但帧是 BGRA」的重建循环）。
#[cfg(windows)]
fn build_and_verify_pipe(
    settings: &VideoSettings,
    adapter_index: u32,
    output_index: u32,
    switch_note: Option<String>,
    effective_monitor: u32,
    use_hdr: bool,
    protocol_v2: bool,
) -> Result<Option<HostGpu>> {
    let encoder = if use_hdr {
        GpuEncoder::Hevc(build_hevc_encoder(settings)?)
    } else {
        GpuEncoder::H264(build_h264_encoder(settings)?)
    };
    let mut pipe = HostGpu::start(
        encoder,
        settings,
        adapter_index,
        output_index,
        switch_note,
        effective_monitor,
        use_hdr,
        protocol_v2,
    )?;
    // v0.3.3 启动试采验证：全纯色即该适配器无效（虚拟显示驱动/输出未激活的
    // 典型形态），直接判失败让上层改试下一候选——不把无效帧推给客户端。
    match verify_gpu_adapter(&mut pipe.dx) {
        GpuProbeVerdict::Pass | GpuProbeVerdict::Neutral => {}
        GpuProbeVerdict::Uniform => {
            return Err(HermitixError::Capture(format!(
                "显卡 #{adapter_index} 输出 {output_index} 启动试采连续为纯色画面（疑似虚拟显示驱动或该输出未接到真实桌面），已验证失败"
            )))
        }
    }
    if use_hdr && pipe.dx.last_frame_format_known() && !pipe.dx.last_frame_is_hdr() {
        tracing::warn!(
            "HDR 管线协商未取得 R10G10B10A2 帧（桌面实际不在 HDR 模式），回落 SDR H.264 链"
        );
        return Ok(None);
    }
    Ok(Some(pipe))
}

/// 编码器卡死判定（纯函数，单测覆盖）：
/// 采集到帧却持续编码不出才算卡死；静止桌面无帧输入（0 帧计数）不算。
/// 阈值 = 3 个帧间隔 × fps 且不低于 90 帧，同时距上次编码输出至少 3 秒。
pub fn gpu_encode_stuck(frames_since_encode: u64, fps: u32, since_output: Duration) -> bool {
    let frame_threshold = (fps as u64 * 3).max(90);
    frames_since_encode >= frame_threshold && since_output >= Duration::from_secs(3)
}

/// 帧是否为「纯色」：稀疏采样（4096 字节步长）至多出现 2 种字节值即判纯色。
/// 用途：识别「不报错但无效」的采集形态——远程会话（RDP 客户端最小化/冻屏）下
/// 合成器只输出纯色，DXGI/GDI 都会如实拿到纯色帧并成功编码推出（现场症状：
/// 推流画面纯色背景、无任何错误日志）。CPU 路径每帧自带完整像素，检测零成本。
/// 注意：真实桌面（哪怕纯色壁纸）通常带光标/部件，采样值会超过 2 种。
pub fn frame_is_uniform(buf: &[u8]) -> bool {
    if buf.is_empty() {
        return false;
    }
    let first = buf[0];
    let mut second: Option<u8> = None;
    let mut i = 1024usize;
    while i < buf.len() {
        let v = buf[i];
        if v != first {
            match second {
                None => second = Some(v),
                Some(s) if s != v => return false,
                _ => {}
            }
        }
        i += 4096;
    }
    true
}

/// 连续纯色多久才值得告警（毫秒）。瞬时纯色（切换瞬间）不告警；
/// 真正纯色的桌面也只提示不阻断——画面如实推流。
pub const UNIFORM_DESKTOP_ALERT_MS: u64 = 2000;

/// 纯色桌面告警策略（纯函数，单测覆盖）：连续纯色达到阈值返回 true。
pub fn uniform_desktop_alert(uniform_ms: u64) -> bool {
    uniform_ms >= UNIFORM_DESKTOP_ALERT_MS
}

/// 连续纯色多久才触发"自动改选适配器"（毫秒，v0.3.3）：2s 告警之后，
/// 若纯色持续到 8s 且仍存在未试候选，则禁选当前适配器并切换下一个。
/// 阈值取得比告警大一档，避免桌面瞬时变化造成适配器震荡。
pub const UNIFORM_DESKTOP_SWITCH_MS: u64 = 8000;

/// 运行期纯色自动改选策略（纯函数，单测覆盖）：连续纯色达到阈值返回 true。
pub fn uniform_desktop_switch(uniform_ms: u64) -> bool {
    uniform_ms >= UNIFORM_DESKTOP_SWITCH_MS
}

/// R6 P1：显示模式 → 有效采集显示器索引（应用内语义，不改系统显示拓扑）。
/// PrimaryOnly 恒主屏（忽略采集显示器选择）；SecondaryOnly 用所选屏
/// （0 = 未选副屏，回退主屏并提示）。以独立参数下传，不改写 settings——
/// settings_changed 仍按用户原始配置判定 Reconfigure。
/// 捕获循环与输入注入循环共用同一裁决（v0.7.1：输入侧据此解析采集矩形）。
fn resolve_effective_monitor(
    settings: &VideoSettings,
    tx: &async_channel::Sender<UiMessage>,
) -> u32 {
    match settings.screen_mode {
        ScreenMode::PrimaryOnly => {
            if settings.monitor_index != 0 {
                let _ = tx.send_blocking(UiMessage::Status(format!(
                    "显示模式为「仅电脑屏幕」：恒推主显示器（忽略采集显示器选择 #{k}）",
                    k = settings.monitor_index
                )));
            }
            0
        }
        ScreenMode::SecondaryOnly => {
            if settings.monitor_index == 0 {
                let _ = tx.send_blocking(UiMessage::Status(
                    "显示模式为「仅第二屏」：采集显示器当前为主屏，本会话按主屏推流——推副屏请到设置页选择".into(),
                ));
            }
            settings.monitor_index
        }
        // R6 P2（v0.11）复制：采集恒为主屏（与仅电脑屏幕同源），差别在
        // FrameMeta 标记 mirror 语义 + 客户端铺满映射（见 needs_frame_meta）。
        ScreenMode::Mirror => {
            let _ = tx.send_blocking(UiMessage::Status(
                "显示模式为「复制」：镜像主显示器内容推流（客户端画面铺满）".into(),
            ));
            0
        }
    }
}

/// 环境性采集失败的重试判定（纯函数，单测覆盖）：`Capture` 类错误（截屏
/// 被拒：主机停在登录界面/会话 0/桌面被远程会话占用）在宽限内可重试——
/// 凭证登录与桌面交还的恢复窗口内拆会话 = 用户观感「登录到一半连接断了」；
/// 网络/协议类错误不重试（重试不会变好），宽限外同样终断。宽限与客户端
/// `needs_guidance` 首帧宽限同源（GUIDE_FIRST_FRAME_GRACE = CAPTURE_GRACE）。
fn capture_failure_retryable(err: &HermitixError, elapsed: Duration) -> bool {
    matches!(err, HermitixError::Capture(_)) && elapsed < CAPTURE_GRACE
}

/// Host 捕获循环：CPU 是可靠基线；设置页选择 GPU 时启用三级 GPU 链。
/// GPU 失败不再是一次性降级：环境性失败（RDP/锁屏/驱动重置）保持 CPU 推流并
/// 后台按 2s→30s 指数退避自动重试 GPU，恢复即切回；永久失败只降级不重试。
/// 设置变化在当前会话内重建，不向客户端发送断流，也不要求重启应用。
// 线程管线参数直传（共享句柄/停止标志/设置表），拆结构体无行为收益，按管线惯例放行。
#[allow(clippy::too_many_arguments)]
fn run_host_capture(
    stop: Arc<AtomicBool>,
    session_stop: Arc<AtomicBool>,
    last_seen: Arc<AtomicU64>,
    socket: Arc<UdpSocket>,
    target: &str,
    ctx: SessionContext,
    tx: &async_channel::Sender<UiMessage>,
    video_settings: Arc<Mutex<VideoSettings>>,
) -> Result<()> {
    // 采集宽限起点（本会话建立时刻）：环境性截屏失败（登录界面/会话 0/
    // 桌面被远控占用）在 CAPTURE_GRACE 内不拆会话，见下方 match 分支。
    let capture_entered = Instant::now();
    // GPU 适配器禁选表（v0.3.3）：本会话内经试采验证失败/运行期 8s 纯色
    // 改选写入；start_gpu_pipe 过滤候选时剔除。仅本会话内存有效——
    // 环境变化（RDP 回本地控制台、驱动重装）后新会话重新裁决。
    #[cfg(windows)]
    let demoted: Arc<Mutex<Vec<u32>>> = Arc::new(Mutex::new(Vec::new()));
    // v0.7.1 画面卡顿修复：采集/编码线程高于正常优先——帧节拍器不能被
    // 同进程其他线程（音频/输入/登录校验）反压拖出节奏抖动。
    raise_thread_priority(ThreadPriority::Media);
    loop {
        let settings = video_settings.lock().unwrap().clone();
        // R6 P1：显示模式决定推流源（resolve_effective_monitor 与输入注入
        // 循环共用同一裁决——副屏采集时鼠标注入落点才对得上采集画面）。
        let effective_monitor = resolve_effective_monitor(&settings, tx);
        // GPU 环境性失败时置真：CPU 路径据此开启后台重试探测。
        let mut gpu_retry = false;
        #[cfg(windows)]
        // R4：JpegSw 档 = GDI 采集 + JPEG 软编全软链——GPU 管线（DXGI+VP+MF H.264）
        // 不适用，即使用户选择了 GPU 后端也改走 CPU，并提示一次（管线重建时重申）。
        if settings.capture_backend == CaptureBackend::Gpu
            && settings.video_encoder == VideoEncoderChoice::JpegSw
        {
            let _ = tx.send_blocking(UiMessage::Status(
                "编码器为「强制 JPEG 软编」：GPU 管线（DXGI + H.264 硬编）不适用，本会话走 CPU(GDI) 采集——需要 GPU 管线请把编码器改回「自动」或「强制 H.264 硬编」".into(),
            ));
        }
        #[cfg(windows)]
        if settings.capture_backend == CaptureBackend::Gpu
            && settings.video_encoder != VideoEncoderChoice::JpegSw
        {
            // R1 v0.7 HDR 管线裁决输入（来自握手上下文，整个会话不变）：
            // 对端 HEVC 能力位 + 协议版本协商 v2。客户端 v0.6 及以下不上报
            // 能力位 → 全链路 H.264 SDR，行为与 v0.6 完全一致。
            let peer_supports_hevc = ctx.peer_supports_hevc();
            let protocol_v2 = ctx.protocol_version >= consts::PROTOCOL_VERSION;
            // 远程会话（RDP 等）下 DXGI Desktop Duplication 不可用：现场实测两种形态
            // ——初始化即失败（0x8000FFFF 灾难性故障），或初始化成功但持续输出
            // 纯色帧（远程客户端最小化/冻屏时合成器只给纯色，且**不报错**）。
            // 两种形态都会把无效画面推给客户端（症状：推流画面纯色背景）。
            // 处置：远程会话一律走 CPU(GDI)——GDI BitBlt 拿的是会话桌面位图，
            // 客户端恢复显示后画面即恢复；回到本地控制台会话再自动/手动回 GPU。
            if crate::winsession::is_remote_session() {
                let _ = tx.send_blocking(UiMessage::Status(format!(
                    "检测到远程会话（{}）：DXGI 桌面复制在 RDP 下不可用（初始化失败或输出纯色无效帧），本次主机改用 CPU(GDI) 采集——回到本地控制台会话后再保存设置即可恢复 GPU 管线",
                    crate::winsession::session_kind()
                )));
                tracing::info!(
                    "远程会话：GPU(DXGI) 采集不可用，主机改用 CPU(GDI) —— {}",
                    crate::winsession::session_kind()
                );
            } else {
                let demoted_snapshot = demoted.lock().unwrap().clone();
                match start_gpu_pipe(
                    &settings,
                    &demoted_snapshot,
                    effective_monitor,
                    peer_supports_hevc,
                    protocol_v2,
                ) {
                    Ok(pipe) => {
                        match host_gpu_loop(
                            pipe,
                            stop.clone(),
                            session_stop.clone(),
                            last_seen.clone(),
                            socket.clone(),
                            target,
                            settings.clone(),
                            ctx.clone(),
                            tx,
                            video_settings.clone(),
                            demoted.clone(),
                        ) {
                            Ok(CaptureFlow::Reconfigure) => continue,
                            Ok(CaptureFlow::Stop) => return Ok(()),
                            Err(e) => {
                                // 运行期管线中断：环境性 → CPU 兜底 + 自动重试。
                                let (msg, retry) = describe_gpu_failure(&e);
                                let _ = tx.send_blocking(UiMessage::Status(msg));
                                gpu_retry = retry;
                            }
                        }
                    }
                    Err(e) => {
                        // 初始化即失败：环境性 → CPU 兜底 + 自动重试。
                        let (msg, retry) = describe_gpu_failure(&e);
                        let _ = tx.send_blocking(UiMessage::Status(msg));
                        gpu_retry = retry;
                    }
                }
            }
        }
        match host_cpu_loop(
            stop.clone(),
            session_stop.clone(),
            last_seen.clone(),
            socket.clone(),
            target,
            settings,
            ctx.clone(),
            tx,
            video_settings.clone(),
            gpu_retry,
            effective_monitor,
        ) {
            Ok(flow) => match flow {
                CaptureFlow::Reconfigure => continue,
                CaptureFlow::Stop => return Ok(()),
            },
            // 环境性采集失败（截屏被拒：主机停在登录界面/会话 0/桌面被远程
            // 会话占用）在宽限内**不拆会话**：凭证登录与桌面交还的恢复窗口
            // 内拆会话 = 用户观感「登录到一半连接断了」（RDP 登录中主机的凭证
            // 登录报障复现路径第二段——host 侧对应 v0.7.1 客户端看门狗宽限）。
            // 桌面恢复（tscon 交还控制台/UAC 确认/本机解锁）后本循环重建采集
            // 管线即自然续推；宽限有界（与客户端 needs_guidance 首帧宽限同源），
            // 超限照旧终断。网络/协议类错误不宽限——重试不会变好。
            Err(e) if capture_failure_retryable(&e, capture_entered.elapsed()) => {
                let _ = tx.send_blocking(UiMessage::Status(format!(
                    "主机暂时无法截屏（{e}）——将在 {} 秒内保持连接等待桌面恢复（凭证登录/会话交还后自动继续推流）",
                    CAPTURE_GRACE.as_secs()
                )));
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Host CPU 捕获路径（Tier3，全平台）：抓屏→缩放→按 MediaKind 编码→加密分片发送
/// （目标=握手来源地址）。编码器由 `auto_encoder` 能力探测：Windows MF H.264
/// （含硬件）优先，JPEG 软编回退。
// 线程管线参数直传（共享句柄/停止标志/设置表），拆结构体无行为收益，按管线惯例放行。
#[allow(clippy::too_many_arguments)]
fn host_cpu_loop(
    stop: Arc<AtomicBool>,
    session_stop: Arc<AtomicBool>,
    last_seen: Arc<AtomicU64>,
    socket: Arc<UdpSocket>,
    target: &str,
    settings: VideoSettings,
    ctx: SessionContext,
    tx: &async_channel::Sender<UiMessage>,
    video_settings: Arc<Mutex<VideoSettings>>,
    // GPU 环境性失败后的重试许可：true 时按 2s→30s 指数退避在后台探测 GPU，
    // 探测成功即返回 Reconfigure 切回 GPU 管线（外层 run_host_capture 重建）。
    gpu_retry: bool,
    // R6 P1：按显示模式解析出的推流源显示器索引（不改写 settings，
    // settings_changed 仍按用户原始配置判定 Reconfigure）。
    effective_monitor: u32,
) -> Result<CaptureFlow> {
    // R1 v0.7：GPU 后台重试探测需带握手裁决位（对端 HEVC 能力 + 协议版本），
    // 在 ctx 移入发送器前取出（SessionContext 非 Copy）。
    #[allow(unused_variables)]
    let retry_caps = (
        ctx.peer_supports_hevc(),
        ctx.protocol_version >= consts::PROTOCOL_VERSION,
    );
    let mut capturer = Capturer::new_for(settings.quality, effective_monitor)?;
    // R6 P2（v0.11）：复制模式本管线标记（mirror 帧头语义；管线级——
    // 设置变更走 Reconfigure 重建本循环，与 effective_monitor 同生命周期）。
    let mirror_on = settings.screen_mode == ScreenMode::Mirror
        && ctx.protocol_version >= consts::PROTOCOL_VERSION;
    if mirror_on {
        let _ = tx.send_blocking(UiMessage::Status(
            "复制模式已开启：客户端将收到镜像标记并铺满画面".into(),
        ));
    }
    // R4：按档位选择编码器；强制硬编不可用 → 提示一次并回落 JPEG（失败回退矩阵）。
    let mut encoder = match select_encoder(
        settings.video_encoder,
        settings.quality,
        settings.fps,
        settings.bitrate_kbps,
    ) {
        Ok(enc) => enc,
        Err(e) => {
            let _ = tx.send_blocking(UiMessage::Status(format!(
                "所选编码器不可用（{e}），本会话回落 JPEG 兼容编码"
            )));
            Box::new(hermitix_media::encoder::JpegEncoder::new(settings.quality))
        }
    };
    encoder.set_keyframe_interval(keyframe_interval_frames(
        settings.keyframe_secs,
        settings.fps,
    ));
    let mut encoder_started = Instant::now();
    let mut encoder_has_output = false;
    let mut sender = SecureFrameSender::shared(socket, ctx);
    let interval = Duration::from_millis(1000 / settings.fps.clamp(1, 240) as u64);
    // R1 P1：HDR 桌面实况按显示器索引每秒重探（与 Capturer::new_for 同一
    // 索引语义；探测失败保守按 SDR，不影响推流）。
    #[cfg(windows)]
    let hdr_detect: Box<dyn Fn() -> String + Send> = {
        let monitor = effective_monitor;
        Box::new(move || hdr_line(hermitix_capture::dxgi::monitor_hdr_active(monitor), false))
    };
    #[cfg(not(windows))]
    let hdr_detect: Box<dyn Fn() -> String + Send> = Box::new(|| String::new());
    let mut ticker = HostTicker::new(encoder.name(), hdr_detect);
    let caps = hermitix_media::encoder_capabilities().join(" / ");
    let _ = tx.send_blocking(UiMessage::Status(format!(
        "加密捕获开始: {}x{}，编码器 {}（能力: {}；会话环境: {}）",
        capturer.size().0,
        capturer.size().1,
        encoder.name(),
        caps,
        crate::winsession::session_kind()
    )));
    // 纯色桌面识别（远程会话「无错误失效」形态）：连续纯色 ≥2s 才提示一次，
    // 画面恢复即复位；仅提示不阻断（画面如实推流，主机侧可查日志区域确认）。
    let mut uniform_since: Option<std::time::Instant> = None;
    let mut uniform_alerted = false;
    // GPU 后台重试探测：仅在环境性失败进入本路径时激活；指数退避 2s→30s 封顶，
    // 探测 = 完整初始化一遍 GPU 管线（成功即 Reconfigure 切回，失败管道丢弃，
    // 下次继续——初始化成本 <100ms，对推流循环无感）。
    let mut gpu_probe_due = Instant::now() + Duration::from_secs(2);
    let mut gpu_probe_gap = Duration::from_secs(2);
    while !stop.load(Ordering::Relaxed) && !session_stop.load(Ordering::Relaxed) {
        if settings_changed(&video_settings, &settings) {
            let _ = tx.send_blocking(UiMessage::Status(
                "视频设置已变化，正在重建采集/编码管线（客户端保持连接）".into(),
            ));
            return Ok(CaptureFlow::Reconfigure);
        }
        if now_millis().saturating_sub(last_seen.load(Ordering::Relaxed)) > PEER_STALE_MS {
            let _ = tx.send_blocking(UiMessage::Status(
                "客户端超时未活动，本会话结束——等待重连或新客户端…".into(),
            ));
            return Ok(CaptureFlow::Stop);
        }
        if gpu_retry && Instant::now() >= gpu_probe_due {
            #[cfg(windows)]
            let gpu_back =
                start_gpu_pipe(&settings, &[], 0, retry_caps.0, retry_caps.1).is_ok();
            #[cfg(not(windows))]
            let gpu_back = false;
            if gpu_back {
                let _ = tx.send_blocking(UiMessage::Status(
                    "GPU 环境已恢复（会话/驱动回到可用状态），切回 GPU 管线".into(),
                ));
                return Ok(CaptureFlow::Reconfigure);
            }
            gpu_probe_gap = (gpu_probe_gap * 2).min(Duration::from_secs(30));
            gpu_probe_due = Instant::now() + gpu_probe_gap;
        }
        let t0 = Instant::now();
        let (rgba, w, h) = capture_cpu_frame(&mut capturer, &settings)?;
        // 纯色帧识别：远程客户端最小化/冻屏、屏幕关闭（黑帧）都会走到这里。
        if frame_is_uniform(&rgba) {
            let since = *uniform_since.get_or_insert_with(Instant::now);
            if !uniform_alerted
                && uniform_desktop_alert(since.elapsed().as_millis() as u64)
            {
                uniform_alerted = true;
                let _ = tx.send_blocking(UiMessage::Status(format!(
                    "主机桌面已持续 2 秒为纯色画面（当前会话：{}）——远程客户端最小化/冻屏、屏幕关闭或 RDP 合成器只输出纯色时会这样；画面如实推流，恢复主机桌面显示即正常",
                    crate::winsession::session_kind()
                )));
            }
        } else {
            uniform_since = None;
            uniform_alerted = false;
        }
        let mut encoded = encoder.encode(&rgba, w, h);
        let stalled = matches!(&encoded, Ok((_, media)) if media.is_empty())
            && !encoder_has_output
            && encoder_started.elapsed() >= Duration::from_secs(2);
        if encoded.is_err() || stalled {
            let reason = match &encoded {
                Err(e) => format!("编码失败：{e}"),
                Ok(_) => "连续 2 秒未产出视频帧".into(),
            };
            let _ = tx.send_blocking(UiMessage::Status(format!(
                "{} 不可用（{reason}），自动切换 JPEG 兼容编码",
                encoder.name()
            )));
            encoder = Box::new(hermitix_media::encoder::JpegEncoder::new(settings.quality));
            encoder_started = Instant::now();
            encoder_has_output = false;
            encoded = encoder.encode(&rgba, w, h);
        }
        let (kind, media) = encoded?;
        let used = t0.elapsed();
        if !media.is_empty() {
            encoder_has_output = true;
            // R6 P2（v0.11）：复制模式给 SDR 帧也挂 FrameMeta（mirror 标记）——
            // 旧端/非 v2 端不受影响（纯 tag_payload 形态不变）。
            let mut payload = tag_payload(kind, &media);
            if mirror_on {
                payload = append_frame_meta(
                    &payload,
                    &FrameMeta {
                        mirror: true,
                        ..FrameMeta::default()
                    },
                );
            }
            let (fid, chunk_n) = match sender.send_frame(&payload, target) {
                Ok(v) => v,
                Err(e) => {
                    let _ = tx.send_blocking(UiMessage::Error(format!(
                        "发送视频分片失败（目标 {target}）：{e}——本会话结束，客户端将自动重连或报错"
                    )));
                    return Err(e);
                }
            };
            ticker.tick(payload.len(), chunk_n, fid, tx);
        }
        if used < interval {
            std::thread::sleep(interval - used);
        }
    }
    Ok(CaptureFlow::Stop)
}

/// GPU Host 管线（Windows，Tier1/Tier2）：DXGI 捕获器 + VideoProcessor 转换器 +
/// MF 编码器（SDR=H.264/NV12，HDR=HEVC Main10/P010，R1 v0.7）。
/// `texture` = Tier1 纹理直送；false = Tier2 读回（编码器非 D3D-aware）。
/// 分辨率变化时重建转换器（编码器按尺寸自动重配）。
#[cfg(windows)]
struct HostGpu {
    dx: DxgiCapturer,
    conv: Option<GpuConverter>,
    in_size: (u32, u32),
    out_size: (u32, u32),
    /// 期望的桌面纹理格式（HDR=R10G10B10A2 / SDR=BGRA）；与帧格式不一致
    /// （HDR 开关切换）即整管重建重协商编码链。
    in_format: DXGI_FORMAT,
    encoder: GpuEncoder,
    texture: bool,
    /// R1 v0.7：本管线是否为 HDR（HEVC Main10 + P010）链。
    hdr: bool,
    /// HDR mastering 峰值亮度（尼特；SDR 为 None）。FrameMeta 的
    /// max_luminance_nits 数据源（启动时取一次——会话内重取无意义）。
    max_luminance: Option<u32>,
    /// R6 P1：解析后的推流源显示器索引（CPU 保活帧采集用，与主推流同屏）。
    monitor_index: u32,
    /// R6 P2（v0.11）：复制模式（FrameMeta mirror 标记；SDR 帧也挂尾随段）。
    mirror: bool,
    /// 实际生效的 DXGI 适配器/输出索引（v0.3.2 自动切换后可能与设置不同，
    /// 供状态播报与排查）。
    adapter_index: u32,
    output_index: u32,
    /// 适配器自动切换说明（用户所选项不可用时由 start_gpu_pipe 填入）。
    switch_note: Option<String>,
}

/// GPU 管线编码器：SDR H.264 与 HDR HEVC Main10 双链（R1 v0.7）。
/// 编码链只在管线启动/重建时定档（会话内不变——HDR 开关切换走整管重建）。
#[cfg(windows)]
enum GpuEncoder {
    H264(H264Encoder),
    Hevc(HevcMain10Encoder),
}

#[cfg(windows)]
impl GpuEncoder {
    fn enable_d3d(&mut self, device: &ID3D11Device) -> bool {
        match self {
            GpuEncoder::H264(e) => e.enable_d3d(device),
            GpuEncoder::Hevc(e) => e.enable_d3d(device),
        }
    }

    fn name(&self) -> String {
        match self {
            GpuEncoder::H264(e) => e.name(),
            GpuEncoder::Hevc(e) => e.name(),
        }
    }

    /// 本编码器对应的线格式 kind（客户端按 kind 字节切解码器）。
    fn media_kind(&self) -> MediaKind {
        match self {
            GpuEncoder::H264(_) => MediaKind::H264,
            GpuEncoder::Hevc(_) => MediaKind::H265,
        }
    }

    /// Tier1：纹理直送编码（NV12 或 P010 纹理，取决于档位）。
    fn encode_texture(&mut self, texture: &ID3D11Texture2D, w: u32, h: u32) -> Result<Vec<u8>> {
        match self {
            GpuEncoder::H264(e) => e.encode_texture(texture, w, h),
            GpuEncoder::Hevc(e) => e.encode_texture(texture, w, h),
        }
    }

    /// Tier2 SDR：NV12 读回 → CPU 样本编码。
    fn encode_nv12(&mut self, bytes: &[u8], w: u32, h: u32) -> Result<Vec<u8>> {
        match self {
            GpuEncoder::H264(e) => e.encode_nv12(bytes, w, h),
            GpuEncoder::Hevc(_) => Err(HermitixError::Media(
                "HEVC 链不接受 NV12 输入（应为 P010）".into(),
            )),
        }
    }

    /// Tier2 HDR：P010 读回 → CPU 样本编码。
    fn encode_p010(&mut self, bytes: &[u8], w: u32, h: u32) -> Result<Vec<u8>> {
        match self {
            GpuEncoder::H264(_) => Err(HermitixError::Media(
                "H.264 链不接受 P010 输入（应为 NV12）".into(),
            )),
            GpuEncoder::Hevc(e) => e.encode_p010(bytes, w, h),
        }
    }
}

#[cfg(windows)]
impl HostGpu {
    /// 探测并组装 GPU 管线；任一级不可用即 Err（上层回退 CPU 路径）。
    /// `adapter_index`/`output_index` 由 `start_gpu_pipe` 按 `gpu_adapter_plan`
    /// 裁决后传入——用户所选无桌面输出（虚拟显示驱动命中）时可能不是设置里的值。
    /// `hdr` = HDR 链（R1 v0.7）：DXGI 请求 R10 桌面格式 + VP 输出 P010 +
    /// HEVC Main10 编码；false = SDR（BGRA→NV12→H.264，v0.6 行为）。
    /// `protocol_v2`（R6 P2 v0.11）：FrameMeta 尾随段载体裁决（mirror 标记
    /// 只在 v2 端挂）。管线参数直传（共享句柄/停止标志），按管线惯例放行。
    #[allow(clippy::too_many_arguments)]
    fn start(
        mut encoder: GpuEncoder,
        settings: &VideoSettings,
        adapter_index: u32,
        output_index: u32,
        switch_note: Option<String>,
        monitor_index: u32,
        hdr: bool,
        protocol_v2: bool,
    ) -> Result<Self> {
        let mut dx = DxgiCapturer::new_with_adapter_output(adapter_index, output_index, hdr)?;
        // R6 P2（v0.11）：复制模式 = 推流源恒主屏 + 帧头 mirror 标记；
        // 协议 < v2 的端不解析 FrameMeta，标记无意义——保持旧行为。
        let mirror = settings.screen_mode == ScreenMode::Mirror && protocol_v2;
        let in_size = dx.current_size();
        let out_size = target_size_for(in_size.0, in_size.1, settings);
        let texture = encoder.enable_d3d(dx.d3d_device());
        let conv = GpuConverter::new(
            dx.d3d_device(),
            dx.d3d_context(),
            in_size.0,
            in_size.1,
            out_size.0,
            out_size.1,
            hdr,
        )?;
        // HDR mastering 峰值亮度：启动时取一次供 FrameMeta 用（会话内不变）。
        let max_luminance = if hdr {
            hermitix_capture::dxgi::output_hdr_max_luminance(adapter_index, output_index)
        } else {
            None
        };
        Ok(Self {
            dx,
            conv: Some(conv),
            in_size,
            out_size,
            in_format: expected_desktop_format(hdr),
            encoder,
            texture,
            hdr,
            max_luminance,
            monitor_index,
            mirror,
            adapter_index,
            output_index,
            switch_note,
        })
    }
}

/// GPU 静止桌面「保活帧」重发间隔：活跃观看端在静止期间至少每 2s
/// 收到一次当前画面（防丢包/解码器漂移；桌面一旦变化即恢复正常推流）。
#[cfg(windows)]
const STANDBY_REFRESH: Duration = Duration::from_secs(2);

/// 静止期保活帧触发判定（纯函数，单测覆盖）：对端活跃且满足其一——
/// ① `peer_newer`：对端活动比上次保活新（新观看端接入，需首帧）；
/// ② 距上次保活已超过 `STANDBY_REFRESH`（周期性重同步）。
/// 对端不活跃（无观看端/已 stale）时不补发——没人看就不采。
#[cfg(windows)]
fn standby_refresh_due(
    peer_active: bool,
    peer_newer: bool,
    since_refresh: Option<Duration>,
) -> bool {
    if !peer_active {
        return false;
    }
    peer_newer || since_refresh.is_none_or(|d| d >= STANDBY_REFRESH)
}

/// GPU Host 主循环：取 GPU 桌面纹理 → VP 转换 NV12 → MF 编码 → 加密分片发送。
/// 桌面纹理的 DXGI 生命周期约束：VP Blt 与编码必须在 release_frame 前完成
/// （resource 纹理仅在两次 ReleaseFrame 之间有效）。
/// v0.5.3 静止期保活帧：桌面完全静止时 DXGI 桌面复制无帧可吐（Ok(None)），
/// 观看端恰在此刻接入会黑屏等到画面变化——静止分支借 CPU(GDI) 补发当前
/// 画面（BitBlt 不依赖画面变化），随后继续 GPU 待机（只补发不常采）。
#[cfg(windows)]
// 线程管线参数直传（共享句柄/停止标志/设置表），拆结构体无行为收益，按管线惯例放行。
#[allow(clippy::too_many_arguments)]
fn host_gpu_loop(
    mut pipe: HostGpu,
    stop: Arc<AtomicBool>,
    session_stop: Arc<AtomicBool>,
    last_seen: Arc<AtomicU64>,
    socket: Arc<UdpSocket>,
    target: &str,
    settings: VideoSettings,
    ctx: SessionContext,
    tx: &async_channel::Sender<UiMessage>,
    video_settings: Arc<Mutex<VideoSettings>>,
    demoted: Arc<Mutex<Vec<u32>>>,
) -> Result<CaptureFlow> {
    let interval = Duration::from_millis(1000 / settings.fps.clamp(1, 240) as u64);
    let mut sender = SecureFrameSender::shared(socket, ctx);
    // R1 P1：HDR 桌面实况按 GPU 管线实际生效的 DXGI（适配器，输出）每秒
    // 重探——自动切换后与设置值可能不同（探测失败保守按 SDR）。
    // R1 P2：编码链档位由管线裁决（pipe.hdr）决定：HDR 桌面 + 对端能力
    // 齐备 → HEVC Main10；否则 SDR 8bit。桌面 HDR 但链为 SDR 时如实注明。
    #[cfg(windows)]
    let hdr_detect: Box<dyn Fn() -> String + Send> = {
        let adapter = pipe.adapter_index;
        let output = pipe.output_index;
        let chain_hdr = pipe.hdr;
        Box::new(move || {
            hdr_line(
                hermitix_capture::dxgi::output_hdr_active(adapter, output),
                chain_hdr,
            )
        })
    };
    #[cfg(not(windows))]
    let hdr_detect: Box<dyn Fn() -> String + Send> = Box::new(|| String::new());
    let mut ticker = HostTicker::new(pipe.encoder.name(), hdr_detect);
    let caps = hermitix_media::encoder_capabilities().join(" / ");
    let path = if pipe.texture {
        "GPU 纹理直送"
    } else {
        "GPU VP 转换 + NV12 回读"
    };
    let _ = tx.send_blocking(UiMessage::Status(format!(
        "加密捕获开始: {}x{}，{}，编码器 {}（显卡 #{}，能力: {}；会话环境: {}）{}",
        pipe.out_size.0,
        pipe.out_size.1,
        path,
        pipe.encoder.name(),
        pipe.adapter_index,
        caps,
        crate::winsession::session_kind(),
        pipe.switch_note
            .as_deref()
            .map(|n| format!("——{n}"))
            .unwrap_or_default()
    )));
    let mut frames_since_encode: u64 = 0;
    let mut last_encode_out = Instant::now();
    let mut last_texture_seen = Instant::now();
    let mut idle_hint_sent = false;
    // v0.5.3 静止期保活帧状态：CPU 捕获器/编码器惰性创建，桌面静止期间复用；
    // refreshed_seen 记录上次保活时见到的对端活动量（更小值 = 期间有新活动）。
    let mut standby: Option<(Capturer, Box<dyn VideoEncoder>)> = None;
    let mut standby_refreshed_seen: u64 = last_seen.load(Ordering::Relaxed);
    let mut standby_last_refresh: Option<Instant> = None;
    // GPU 路径周期性纯色质检（v0.3.2）：Tier1 零 CPU 设计无法逐帧校验，
    // 每 2s 借一帧 staging 只读采样（frame_is_uniform），连续纯色 ≥2s 告警
    // 一次、画面恢复即复位；借帧失败/超时不影响主管线（桌面静止无帧不算）。
    let mut uniform_probe_at = Instant::now();
    let mut uniform_since: Option<std::time::Instant> = None;
    let mut uniform_alerted = false;
    while !stop.load(Ordering::Relaxed) && !session_stop.load(Ordering::Relaxed) {
        if settings_changed(&video_settings, &settings) {
            let _ = tx.send_blocking(UiMessage::Status(
                "视频设置已变化，正在重建 GPU 管线（客户端保持连接）".into(),
            ));
            return Ok(CaptureFlow::Reconfigure);
        }
        // 周期性纯色质检：v0.3.4 起双链采样——
        // ① 内容链（VP→NV12→BGRA，即 Tier2 编码实际喂的像素）：权威信号；
        //    原始 BGRA 桌面纹理顺带采样，用于区分「桌面本身纯色（远端/锁屏）」
        //    与「转换链损坏（VP 源矩形空渲染等中间层缺陷）」。
        // v0.3.3 及以前只读原始 BGRA，对中间层纯色完全失明（现场：主机日志
        // 无任何告警，客户端与本机预览却全纯色——VP 空源矩形实锤，见 gpu.rs）。
        if uniform_probe_at.elapsed() >= Duration::from_secs(2) {
            uniform_probe_at = Instant::now();
            let raw = match pipe.dx.capture_bgra() {
                Ok(Some(bgra)) => {
                    let u = frame_is_uniform(&bgra);
                    pipe.dx.release_frame();
                    Some(u)
                }
                _ => {
                    pipe.dx.release_frame();
                    None // 超时无帧 = 桌面静止，不算纯色
                }
            };
            // 内容链：回读最近一次转换的输出 → BGRA（与 Tier2 编码实际喂的像素同源）。
            // HDR 链的 VP 输出是 P010（16bit 布局），NV12→BGRA 质检不适用——
            // 原文 BGRA（R10 桌面纹理，同样 4 字节/像素）采样仍照常生效。
            let chain = if pipe.hdr {
                None
            } else {
                pipe.conv.as_mut().and_then(|c| {
                    c.readback_nv12().ok().map(|(bytes, _)| {
                        let (tw, th) = pipe.out_size;
                        let y_len = (tw * th) as usize;
                        if bytes.len() >= y_len + y_len / 2 {
                            let bgra = hermitix_media::nv12::nv12_to_bgra(
                                &bytes[..y_len],
                                &bytes[y_len..y_len + y_len / 2],
                                tw,
                                th,
                            );
                            frame_is_uniform(&bgra)
                        } else {
                            true // 长度异常按坏处理
                        }
                    })
                })
            };
            // 判定以内容链为准：回读失败时退回原始 BGRA，再不行按静止不算。
            let sampled = match chain {
                Some(u) => Some(u),
                None => raw,
            };
            if sampled == Some(true) {
                let since = *uniform_since.get_or_insert_with(std::time::Instant::now);
                let uniform_ms = since.elapsed().as_millis() as u64;
                if !uniform_alerted && uniform_desktop_alert(uniform_ms) {
                    uniform_alerted = true;
                    let cause = if chain == Some(true) && raw == Some(false) {
                        "GPU 转换链（VideoProcessor→NV12）输出纯色——转换器异常（如 VP 源矩形空渲染），推给客户端的画面无效"
                    } else {
                        "所选显卡/输出可能未接到真实桌面（虚拟显示驱动常见），或桌面处于锁屏/冻屏"
                    };
                    let _ = tx.send_blocking(UiMessage::Status(format!(
                        "GPU 采集画面已持续 2 秒为纯色（显卡 #{} 输出 {}）——{cause}；请检查设置页「显卡/显示器」选择，画面本身在如实推流",
                        pipe.adapter_index, pipe.output_index
                    )));
                }
                // v0.3.3 第三层闭环：8s 仍纯色且还有未禁选候选 → 禁选当前适配器，
                // 交回外层换下一个候选（避免把无效画面一路推完整个会话）。
                if uniform_desktop_switch(uniform_ms) {
                    let alternatives = hermitix_capture::dxgi::enumerate_adapters();
                    let plan = hermitix_capture::dxgi::gpu_adapter_plan(
                        &alternatives,
                        settings.gpu_adapter,
                    );
                    let banned = demoted.lock().unwrap().clone();
                    let next = plan
                        .candidates
                        .iter()
                        .copied()
                        .find(|a| !banned.contains(a) && *a != pipe.adapter_index);
                    if let Some(next_adapter) = next {
                        demoted.lock().unwrap().push(pipe.adapter_index);
                        let _ = tx.send_blocking(UiMessage::Status(format!(
                            "GPU 采集画面持续 8 秒为纯色（显卡 #{} 输出 {}）——试采证据判定该适配器未产出真实桌面（虚拟显示驱动/输出未激活常见），已禁选并自动切换到显卡 #{}",
                            pipe.adapter_index, pipe.output_index, next_adapter
                        )));
                        tracing::info!(
                            "GPU 运行期自动改选: #{} 连续 8s 纯色 → 禁选，改试 #{}",
                            pipe.adapter_index,
                            next_adapter
                        );
                        return Ok(CaptureFlow::Reconfigure);
                    }
                    // 无剩余候选：维持告警，不回灌死循环；文案提示已全部试过。
                    if !uniform_alerted {
                        uniform_alerted = true;
                        let _ = tx.send_blocking(UiMessage::Status(format!(
                            "GPU 采集画面持续为纯色（显卡 #{} 输出 {}）——全部候选适配器均已试采验证或纯色，当前会话不再自动改选；若正在进行向日葵/ToDesk 等远控，请结束远控会话后重试",
                            pipe.adapter_index, pipe.output_index
                        )));
                    }
                }
            } else {
                uniform_since = None;
                uniform_alerted = false;
            }
        }
        // 编码器卡死判定：有帧进来却编码不出才算卡死。静止桌面 DuplicateOutput
        // 本就周期性无帧（见 screen_activity 说明），frames_since_encode 不增长，
        // 不会误触回退——这是 v0.3.0 修复「看静止画面被踢到 CPU」的根因点。
        if gpu_encode_stuck(frames_since_encode, settings.fps, last_encode_out.elapsed()) {
            return Err(HermitixError::Capture(format!(
                "GPU 连续 {frames_since_encode} 帧无编码输出（编码器卡死），切换 CPU"
            )));
        }
        if now_millis().saturating_sub(last_seen.load(Ordering::Relaxed)) > PEER_STALE_MS {
            let _ = tx.send_blocking(UiMessage::Status(
                "客户端超时未活动，本会话结束——等待重连或新客户端…".into(),
            ));
            return Ok(CaptureFlow::Stop);
        }
        let t0 = Instant::now();
        let tex = match pipe.dx.frame_texture() {
            Ok(Some(t)) => {
                frames_since_encode += 1;
                last_texture_seen = Instant::now();
                idle_hint_sent = false;
                t
            }
            Ok(None) => {
                // 桌面静止（正常语义，非故障）：降频轮询省 CPU，仅提示一次。
                if !idle_hint_sent
                    && last_texture_seen.elapsed() >= Duration::from_secs(2)
                {
                    idle_hint_sent = true;
                    let _ = tx.send_blocking(UiMessage::Status(
                        "桌面静止，GPU 管线待机（不触发回退；画面变化即恢复推流）".into(),
                    ));
                }
                // v0.5.3 静止期保活帧：DXGI 复制在画面不变时无帧可吐，活跃
                // 观看端（尤其新接入）会黑屏等到画面变化。借 CPU(GDI BitBlt)
                // 补发当前桌面一帧，随后继续 GPU 待机——只补发不常采。
                let seen_now = last_seen.load(Ordering::Relaxed);
                let peer_active =
                    now_millis().saturating_sub(seen_now) <= PEER_STALE_MS;
                let since_refresh = standby_last_refresh.map(|t| t.elapsed());
                if standby_refresh_due(peer_active, seen_now > standby_refreshed_seen, since_refresh)
                {
                    if standby.is_none() {
                        match Capturer::new_for(settings.quality, pipe.monitor_index) {
                            Ok(cap) => {
                                // R4：保活帧编码器同样按档位选择；强制硬编不可用
                                // 时保活帧是尽力而为路径，仅记日志回落 JPEG。
                                let mut enc = match select_encoder(
                                    settings.video_encoder,
                                    settings.quality,
                                    settings.fps,
                                    settings.bitrate_kbps,
                                ) {
                                    Ok(enc) => enc,
                                    Err(e) => {
                                        tracing::warn!(
                                            "静止期保活帧：所选编码器不可用（{e}），保活帧改用 JPEG"
                                        );
                                        Box::new(hermitix_media::encoder::JpegEncoder::new(
                                            settings.quality,
                                        ))
                                    }
                                };
                                enc.set_keyframe_interval(keyframe_interval_frames(
                                    settings.keyframe_secs,
                                    settings.fps,
                                ));
                                standby = Some((cap, enc));
                            }
                            Err(e) => tracing::debug!(
                                "静止期保活帧：CPU 捕获器不可用（{e}），本周期跳过"
                            ),
                        }
                    }
                    if let Some((cap, enc)) = standby.as_mut() {
                        // 新观看端接入（期间有新活动）→ 强制关键帧：H.264
                        // 解码器无 IDR 不出图，保活帧必须可当首帧用。
                        if seen_now > standby_refreshed_seen {
                            enc.request_keyframe();
                        }
                        match capture_cpu_frame(cap, &settings) {
                            Ok((rgba, w, h)) => match enc.encode(&rgba, w, h) {
                                Ok((kind, media)) if !media.is_empty() => {
                                    let payload = tag_payload(kind, &media);
                                    match sender.send_frame(&payload, target) {
                                        Ok((fid, chunk_n)) => {
                                            ticker.tick(payload.len(), chunk_n, fid, tx);
                                            standby_refreshed_seen = seen_now;
                                            standby_last_refresh = Some(Instant::now());
                                        }
                                        Err(e) => {
                                            let _ = tx.send_blocking(UiMessage::Error(format!(
                                                "静止期保活帧发送失败（目标 {target}）：{e}"
                                            )));
                                            return Err(e);
                                        }
                                    }
                                }
                                Ok(_) => {}
                                Err(e) => tracing::debug!(
                                    "静止期保活帧编码失败（{e}），下周期重试"
                                ),
                            },
                            Err(e) => tracing::debug!(
                                "静止期保活帧采集失败（{e}），下周期重试"
                            ),
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            Err(e) => return Err(e),
        };
        // HDR 桌面开关切换：桌面纹理格式变了（R10G10B10A2↔BGRA），编码链
        // （HEVC/P010 vs H.264/NV12）按帧切不了——整管重建让裁决重跑
        // （关闭后回 SDR、开启后按新能力上 HDR）。桌面完全静止时 DDS 格式
        // 不变，不触发重建。
        let frame_format = desktop_texture_format(&tex);
        if frame_format != pipe.in_format {
            let _ = tx.send_blocking(UiMessage::Status(format!(
                "桌面 HDR 模式变化（{} → 编码链重协商），GPU 管线重建（客户端保持连接）",
                if pipe.hdr { "HDR" } else { "SDR" }
            )));
            pipe.dx.release_frame();
            return Ok(CaptureFlow::Reconfigure);
        }
        // 分辨率切换：转换器 CONTENT_DESC 绑定输入尺寸，必须重建（编码器自动重配）。
        let cur = pipe.dx.current_size();
        if cur != pipe.in_size || pipe.conv.is_none() {
            let out = target_size_for(cur.0, cur.1, &settings);
            {
                let c = GpuConverter::new(
                pipe.dx.d3d_device(),
                pipe.dx.d3d_context(),
                cur.0,
                cur.1,
                out.0,
                out.1,
                pipe.hdr,
            )?;
                pipe.conv = Some(c);
                pipe.in_size = cur;
                pipe.out_size = out;
                let _ = tx.send_blocking(UiMessage::Status(format!(
                    "分辨率变化 → GPU 管线重建（输入 {cur:?} → 输出 {out:?}）"
                )));
            }
        }
        let (tw, th) = pipe.out_size;
        // GPU 转换：环池纹理引用（编码器持有期由 4 环池隔离）。
        let converted = pipe
            .conv
            .as_mut()
            .ok_or_else(|| HermitixError::Capture("GPU 转换器缺失".into()))?
            .convert(&tex)?;
        // 编码：Tier1 纹理直送；失败降级 Tier2 读回（CPU 样本，NV12/P010
        // 按当前编码链选读回格式）。
        let media = if pipe.texture {
            match pipe.encoder.encode_texture(converted, tw, th) {
                Ok(m) => m,
                Err(e) => {
                    let _ = tx.send_blocking(UiMessage::Status(format!(
                        "GPU 纹理编码失败，降级读回编码（{e}）"
                    )));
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
            frames_since_encode = 0;
            last_encode_out = Instant::now();
            let mut payload = tag_payload(pipe.encoder.media_kind(), &media);
            // R1 v0.7 HDR：方差 + PQ 元数据随帧同行（协商 v2 端专用尾随段；
            // HDR 链组装前提已含 protocol_v2 与 peer_caps，此处必然成立）。
            // R6 P2（v0.11）：SDR + 复制模式同样挂尾随段（mirror 标记）——
            // 统一走 needs_frame_meta 裁决（旧端/非 v2 端此段不存在）。
            if needs_frame_meta(pipe.hdr, pipe.mirror) {
                let meta = if pipe.hdr {
                    FrameMeta {
                        color_depth: ColorDepth::Hdr10,
                        color_space: ColorSpace::Bt2020Pq,
                        display_slot: 0,
                        max_luminance_nits: pipe.max_luminance,
                        mirror: pipe.mirror,
                    }
                } else {
                    FrameMeta {
                        mirror: true,
                        ..FrameMeta::default()
                    }
                };
                payload = append_frame_meta(&payload, &meta);
            }
            let (fid, chunk_n) = match sender.send_frame(&payload, target) {
                Ok(v) => v,
                Err(e) => {
                    let _ = tx.send_blocking(UiMessage::Error(format!(
                        "发送视频分片失败（目标 {target}）：{e}——本会话结束，客户端将自动重连或报错"
                    )));
                    return Err(e);
                }
            };
            ticker.tick(payload.len(), chunk_n, fid, tx);
        }
        if used < interval {
            std::thread::sleep(interval - used);
        }
    }
    Ok(CaptureFlow::Stop)
}

/// Tier2 编码：GPU→CPU 读回（NV12 或 P010，按当前编码链）→ CPU 样本编码。
#[cfg(windows)]
fn tier2_encode(pipe: &mut HostGpu, tw: u32, th: u32) -> Result<Vec<u8>> {
    let (bytes, _pitch) = pipe
        .conv
        .as_mut()
        .ok_or_else(|| HermitixError::Capture("GPU 转换器缺失".into()))?
        .readback_nv12()?;
    if pipe.hdr {
        pipe.encoder.encode_p010(&bytes, tw, th)
    } else {
        pipe.encoder.encode_nv12(&bytes, tw, th)
    }
}

/// 流目标尺寸：宽=0 为原生；高=0 按宽度等比缩窄；宽和高均非 0 时精确输出。
/// 宽高始终取偶，满足 NV12/H.264；最小 2×2。
fn target_size_for(w: u32, h: u32, settings: &VideoSettings) -> (u32, u32) {
    let even = |value: u32| value.max(2) & !1;
    if settings.stream_width == 0 {
        return (even(w), even(h));
    }
    if settings.stream_height > 0 {
        return (even(settings.stream_width), even(settings.stream_height));
    }
    let max_width = settings.stream_width.max(2);
    let (w, h) = if w > max_width {
        (max_width, h.saturating_mul(max_width) / w.max(1))
    } else {
        (w, h)
    };
    (even(w), even(h))
}

/// CPU 主动采集并按同一目标尺寸规则缩放；GPU 与 CPU 的设置语义一致。
fn capture_cpu_frame(
    capturer: &mut Capturer,
    settings: &VideoSettings,
) -> Result<(Vec<u8>, u32, u32)> {
    let target = target_size_for(capturer.size().0, capturer.size().1, settings);
    let (bytes, w, h) = capturer.capture_rgba()?;
    if (w, h) == target {
        return Ok((bytes, w, h));
    }
    let image = image::RgbaImage::from_raw(w, h, bytes)
        .ok_or_else(|| HermitixError::Capture("捕获 RGBA 缓冲尺寸异常".into()))?;
    // v0.4.0.1：Nearest → Triangle（双线性）。最近邻在 1080p→1280 这类
    // 非整数倍降采样下产生锯齿/闪烁文本边缘，是「糊」的第二根因；
    // 双线性开销在 30fps 预算内可忽略，文字锐度可感知提升。
    let resized = image::imageops::resize(
        &image,
        target.0,
        target.1,
        image::imageops::FilterType::Triangle,
    );
    Ok((resized.into_raw(), target.0, target.1))
}

/// R1：HDR 桌面实况文案（探测结果 + 实际编码链档位 → 设置页「HDR 桌面」行）。
/// `hdr_chain` = 当前管线是否 HDR 链（HEVC Main10）：HDR 桌面但链为 SDR
/// （客户端未上报 HEVC 能力/协议未到 v2/用户显式选 8bit 档/本机无 HEVC
/// 编码器）时如实注明，不把「桌面 HDR」包装成「画面 HDR」。
#[cfg(windows)]
fn hdr_line(active: bool, hdr_chain: bool) -> String {
    if !active {
        "HDR 桌面：关闭".into()
    } else if hdr_chain {
        "HDR 桌面：开启（编码链 HDR 10bit）".into()
    } else {
        "HDR 桌面：开启（编码链 SDR 8bit）".into()
    }
}

/// Host 侧每秒统计上报器（GPU/CPU 路径共用）：攒帧数/字节/分片数，每秒一次
/// Stats + Status 上报（发送失败静默——UI 通道关闭时不应影响管线）。
/// `encoder` = 当前生效编码器名（R4 设置页「当前生效编码器」实况的数据源）。
/// `hdr_detect` = R1 P1 HDR 桌面探测闭包（每秒重查一次；CPU 路径按显示器
/// 索引、GPU 路径按实际生效的 DXGI（适配器，输出）注入）。
struct HostTicker {
    frames: u64,
    bytes: u64,
    chunks: u64,
    last: Instant,
    encoder: String,
    hdr_detect: Box<dyn Fn() -> String + Send>,
}

impl HostTicker {
    fn new(encoder: String, hdr_detect: Box<dyn Fn() -> String + Send>) -> Self {
        Self {
            frames: 0,
            bytes: 0,
            chunks: 0,
            last: Instant::now(),
            encoder,
            hdr_detect,
        }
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
        if elapsed < Duration::from_secs(1) {
            return;
        }
        let secs = elapsed.as_secs_f64().max(1e-6);
        let _ = tx.send_blocking(UiMessage::Stats(StreamStats {
            host: true,
            fps: self.frames as f64 / secs,
            mbps: self.bytes as f64 * 8.0 / secs / 1e6,
            chunks: self.chunks,
            encoder: self.encoder.clone(),
            hdr: (self.hdr_detect)(),
            ..Default::default()
        }));
        // 诊断行走 HostTick 而非 Status：UI 只写日志面板，不刷状态行摘要。
        let _ = tx.send_blocking(UiMessage::HostTick(format!(
            "Host 加密推送 {:.1} fps（帧 #{fid}，分片 {}/s）",
            self.frames as f64 / secs,
            self.chunks
        )));
        self.last = now;
        self.frames = 0;
        self.bytes = 0;
        self.chunks = 0;
    }
}

/// 客户端首帧/播放中断诊断：明确区分网络收包、重组认证和解码器输出。
fn client_video_diagnostic(
    video_packets: u64,
    decode_inputs: u64,
    decode_waiting: u64,
    decode_errors: u64,
    rx: hermitix_transport::secure::FrameReceiveStats,
) -> String {
    format!(
        "视频诊断：UDP 分片 {video_packets} · 完整解密 {} · 重组中 {} · 不完整丢弃 {} · 认证失败 {} · 解码输入 {decode_inputs} · 等待输出 {decode_waiting} · 解码错误 {decode_errors}",
        rx.completed, rx.assembling, rx.incomplete_dropped, rx.auth_failed,
    )
}

/// Client 分发循环：同一 socket 收包 → 按 stream_kind 分流：
/// 视频分片重组解密 → 按 MediaKind 解码 → BGRA8 → UI；音频分片 → 抖动缓冲。
/// `jitter` 为 Some 时启用音频通道（分发与视频共用同一 UDP 端口）。
/// 解码器按 MediaKind 懒创建并跨帧复用（H.264 解码器需维持参考帧/SPS 状态）。
/// 线程管线参数直传：拆参数结构体会拉长全部调用点且无行为收益，按管线惯例放行。
#[allow(clippy::too_many_arguments)]
fn run_client_frames(
    stop: Arc<AtomicBool>,
    socket: Arc<UdpSocket>,
    ctx: SessionContext,
    tx: &async_channel::Sender<UiMessage>,
    jitter: Option<(Arc<Mutex<AudioJitterBuffer>>, Arc<AtomicBool>)>,
    decoder_choice: VideoDecoderChoice,
    // v0.7.1 远程登录卡死修复：凭证登录在途标志（与 Runtime 共享）。
    auth_pending: Arc<AtomicBool>,
    // v0.7.1 远程登录卡死修复：握手回报主机桌面不可见（needs_guidance）——
    // 用户在引导卡内完成登录前首帧不会来，首帧宽限放宽（有界）。
    host_guidance: bool,
) -> Result<()> {
    let mut receiver = SecureFrameReceiver::detached(ctx.clone());
    let mut audio_rx = jitter.as_ref().map(|_| SecureAudioReceiver::detached(ctx.clone()));
    // M4-C：凭证登录结果回执（Host → Client，av_key 域）：主机校验结论直达观看页。
    let mut cred_result_rx = SecureCredentialReceiver::detached(ctx.clone(), CredFlow::Result);
    // M4-E：显示模式回执接收（Host → Client，av_key 域）。
    let mut display_result_rx = SecureDisplayReceiver::detached(ctx.clone(), DisplayFlow::Result);
    // R3：主机指令回执接收（Host → Client，av_key 域）。
    let mut command_result_rx = SecureCommandReceiver::detached(ctx.clone(), CommandFlow::Result);
    // v0.6 按键映射（修 A6）：输入回执 Nack 接收（Host → Client，av_key 域）。
    let mut nack_rx = SecureNackReceiver::detached(ctx.clone());
    let mut jpeg_dec: Option<Box<dyn VideoDecoder>> = None;
    let mut h264_dec: Option<Box<dyn VideoDecoder>> = None;
    // R1 HDR（v0.7）：HEVC 解码槽（客户端回放切片接入真解码器；此前
    // media 层 select_decoder 对 H265 返回显式「不支持」，异常场景报错）。
    let mut hevc_dec: Option<Box<dyn VideoDecoder>> = None;
    let mut h264_size: Option<(u32, u32)> = None;
    // R6 P2（v0.11）：上次上报的镜像标记（变化才发 UiMessage::MirrorView）。
    let mut last_mirror_view = false;
    socket
        .set_read_timeout(Some(Duration::from_millis(DISPATCH_TIMEOUT_MS)))
        .map_err(|e| HermitixError::Network(e.to_string()))?;
    let _ = tx.send_blocking(UiMessage::Status(
        "加密 Client 已监听（单端口 48010）".into(),
    ));
    let mut buf = vec![0u8; 65535];
    let mut last_stat = Instant::now();
    let mut frames = 0u64;
    let mut lost = 0u64;
    let mut bytes = 0u64;
    let mut prev_fid: Option<u64> = None;
    let mut audio_frames = 0u64;
    let mut decoder_named = false;
    // R1 HDR（v0.7 P2-C）：首帧 HDR 状态行只报一次（后续由观看页统计行实况呈现）。
    let mut hdr_reported = false;
    let started = Instant::now();
    let mut last_decoded: Option<Instant> = None;
    // v0.7.1 远程登录卡死修复：auth_pending 置位起点（回执到达即清零重算）。
    let mut auth_started: Option<Instant> = None;
    // v0.7.1 远程登录卡死修复：主机桌面不可见的登录窗口，首帧宽限放宽（有界）。
    let first_frame_grace = if host_guidance {
        GUIDE_FIRST_FRAME_GRACE
    } else {
        FIRST_FRAME_TIMEOUT
    };
    let mut last_diag = Instant::now();
    let mut video_packets = 0u64;
    let mut decode_inputs = 0u64;
    let mut decode_waiting = 0u64;
    let mut decode_errors = 0u64;
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        // v0.7.1 远程登录卡死修复：跟踪凭证登录在途窗口的起点。
        if auth_pending.load(Ordering::Relaxed) {
            if auth_started.is_none() {
                auth_started = Some(now);
            }
        } else {
            auth_started = None;
        }
        let diagnostic = client_video_diagnostic(
            video_packets,
            decode_inputs,
            decode_waiting,
            decode_errors,
            receiver.stats(),
        );
        if last_diag.elapsed() >= Duration::from_secs(2) {
            let _ = tx.send_blocking(UiMessage::Status(diagnostic.clone()));
            last_diag = now;
        }
        // v0.7.1：登录在途（宽限内）时看门狗暂停——主机 LogonUserW + tscon
        // 切换桌面期间采集暂停属预期，不应误拆正在登录的会话。
        let watchdog_paused = stall_watchdog_paused(
            auth_pending.load(Ordering::Relaxed),
            auth_started.map(|t| now.duration_since(t)),
        );
        if !watchdog_paused {
            if let Some(reason) = video_stall_reason(started, last_decoded, now, first_frame_grace)
            {
                return Err(HermitixError::Network(format!("{reason}；{diagnostic}")));
            }
        }
        let (n, _) = match socket.recv_from(&mut buf) {
            Ok(v) => v,
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(e) => return Err(HermitixError::Network(format!("接收加密帧失败: {e}"))),
        };
        let packet_kind = stream_kind(&buf[..n]);
        if packet_kind == StreamKind::Video {
            video_packets += 1;
        }
        // 音频分流：解密 → 抖动缓冲（seq = 音频帧号，晚到/空洞由缓冲处理）。
        // M4-C 凭证回执分流：主机校验结论 → UI 引导卡片状态行（与音视频互不干扰）。
        if packet_kind == StreamKind::CredResult {
            if let Some(CredPacket::Report(report)) = cred_result_rx.feed_packet(&buf[..n]) {
                // v0.7.1 远程登录卡死修复：回执到达 = 登录窗口结束，看门狗
                // 立即恢复常规（桌面已切换/登录已终结，不再有宽限语义）。
                auth_pending.store(false, Ordering::Relaxed);
                auth_started = None;
                let _ = tx.send_blocking(UiMessage::LoginReport(report));
            }
            continue;
        }
        // M4-E 显示模式回执分流：主机执行结论 → UI 观看页显示模式区。
        if packet_kind == StreamKind::DisplayResult {
            if let Some(DisplayPacket::Report(report)) =
                display_result_rx.feed_packet(&buf[..n])
            {
                let _ = tx.send_blocking(UiMessage::DisplayReport(report));
            }
            continue;
        }
        // R3 主机指令回执分流：受理/失败结论 → UI 观看页与日志面板。
        if packet_kind == StreamKind::CommandResult {
            if let Some(CommandPacket::Report(report)) = command_result_rx.feed_packet(&buf[..n])
            {
                let _ = tx.send_blocking(UiMessage::HostCommandReport(report));
            }
            continue;
        }
        // v0.6 按键映射（修 A6）：输入回执 Nack 分流——主机注入失败
        // （未知键名/不支持组合）→ UI 非模态提示；seq 不匹配自检 ping
        // 的映射条目时仅进日志，不打扰用户。
        if packet_kind == StreamKind::InputResult {
            if let Some(nack) = nack_rx.feed_packet(&buf[..n]) {
                let _ = tx.send_blocking(UiMessage::InputNack(nack));
            }
            continue;
        }
        if let Some(audio_rx) = audio_rx.as_mut() {
            if packet_kind == StreamKind::Audio {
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
                    if audio_frames.is_multiple_of(100) {
                        let level = jitter
                            .as_ref()
                            .and_then(|(j, _)| j.lock().ok().map(|g| g.level_ms()))
                            .unwrap_or(0);
                        let _ = tx.send_blocking(UiMessage::AudioLevel(level));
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
                    let _ = tx.send_blocking(UiMessage::Error(
                        "视频载荷格式非法（缺 MediaKind 标签）".into(),
                    ));
                    continue;
                }
            };
            // R1 HDR（v0.7 P2-C）：协议 v2 下剥离尾随 FrameMeta（幂等安全——
            // 无合法尾随段（旧端/帧类型不符）时 strip 返回 None，载荷原样可用；
            // 主机仅对 pipe.hdr 帧附加，SDR 帧不挂载）。位深/色彩空间决定
            // HDR 实况：HDR 帧走 HEVC Main10 同步解码 + P010→BGRA
            // PQ→SDR Reinhard(203nit) 色调映射（media 层 p010 管线）。
            let (data, hdr_now, mirror_now) = if ctx.protocol_version >= consts::PROTOCOL_VERSION {
                match strip_frame_meta(data) {
                    Some((stripped, meta)) => (
                        stripped,
                        matches!(meta.color_depth, ColorDepth::Hdr10)
                            || matches!(meta.color_space, ColorSpace::Bt2020Pq),
                        meta.mirror,
                    ),
                    None => (data, false, false),
                }
            } else {
                (data, false, false)
            };
            // R6 P2（v0.11）：镜像标记变化才报 UI（每帧必报会把消息泵打爆）；
            // 主机切模式后首帧即触发，断线重连以新会话首帧重新同步。
            if mirror_now != last_mirror_view {
                last_mirror_view = mirror_now;
                let _ = tx.send_blocking(UiMessage::MirrorView(mirror_now));
            }
            if kind == MediaKind::H264 {
                let annexb = hermitix_media::annexb::lp_to_annexb(data);
                if let Some(size) = hermitix_media::sps::frame_size(&annexb) {
                    if h264_size.is_some_and(|old| old != size) {
                        // MS H.264 MFT 热改输入/输出类型后可能持续 NEED_MORE_INPUT。
                        // 先释放旧 MFT，再创建新实例；socket、握手和输入线程均保持。
                        h264_dec = None;
                        let _ = tx.send_blocking(UiMessage::Status(format!(
                            "H.264 分辨率变化 {:?} → {size:?}，正在重建解码器",
                            h264_size.unwrap(),
                        )));
                    }
                    h264_size = Some(size);
                }
            }
            let slot = match kind {
                MediaKind::Jpeg => &mut jpeg_dec,
                MediaKind::H264 => &mut h264_dec,
                MediaKind::H265 => &mut hevc_dec,
            };
            if slot.is_none() {
                // R4：按配置档位选择解码器（JPEG 载荷恒软解；档位只约束 H.264 路径）。
                *slot = Some(select_decoder(decoder_choice, kind));
            }
            if let Some(dec) = slot.as_mut() {
                // 首帧时上报解码器（编码器指示，统计面板常驻信息）。
                if !decoder_named {
                    decoder_named = true;
                    let _ = tx.send_blocking(UiMessage::Status(format!(
                        "加密 Client 接收中（解码器 {}）",
                        dec.name()
                    )));
                }
                decode_inputs += 1;
                match dec.decode(data) {
                    Ok(Some((w, h, bgra))) => {
                        last_decoded = Some(Instant::now());
                        // R1 HDR（v0.7 P2-C）：首帧 HDR 解码成功才报「已接入」
                        // ——能力位与帧元数据只是声明，画面真到呈现端才算数。
                        if hdr_now && !hdr_reported {
                            hdr_reported = true;
                            let _ = tx.send_blocking(UiMessage::Status(
                                "HDR 10bit 流已接入（PQ 色调映射至 SDR 呈现）".into(),
                            ));
                        }
                        // frame_id 跳变 = 丢帧（分片丢失/解密失败/超时清除）。
                        if let Some(p) = prev_fid {
                            if fid > p + 1 {
                                lost += fid - p - 1;
                            }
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
                            let _ = tx.send_blocking(UiMessage::Stats(StreamStats {
                                host: false,
                                fps: frames as f64 / secs,
                                mbps: bytes as f64 * 8.0 / secs / 1e6,
                                chunks: 0,
                                lost,
                                audio_ms,
                                underruns,
                                encoder: String::new(),
                                // R1 HDR（v0.7 P2-C）：HDR 帧在链实时标注（观看页
                                // 统计行尾追加；SDR 帧留空——「空」即 SDR 现状）。
                                hdr: if hdr_now {
                                    "HDR 10bit（PQ→SDR）".into()
                                } else {
                                    String::new()
                                },
                            }));
                            last_stat = Instant::now();
                            frames = 0;
                            lost = 0;
                            bytes = 0;
                        }
                        // 停机前最后一道闸（v0.4.0.1）：帧已解码完成但停机标志
                        // 可能在此刻才被置位——不再把画面推给已停的 UI 通道。
                        // 否则 stop() 返回后通道里会残留一帧「合法在途帧」，
                        // 被停机语义误判为持续产出。
                        if stop.load(Ordering::Relaxed) {
                            return Ok(());
                        }
                        let _ = tx.send_blocking(UiMessage::Frame(fid, bgra, w, h));
                    }
                    Ok(None) => {
                        decode_waiting += 1;
                    }
                    Err(e) => {
                        decode_errors += 1;
                        let _ = tx.send_blocking(UiMessage::Error(format!(
                            "{} 解码失败: {e}",
                            kind.label()
                        )));
                    }
                }
            }
        }
    }
    Ok(())
}

/// Host 输入分发循环：同一 socket 收包 → 输入事件解密 → 注入系统。
/// 线程管线参数直传：拆参数结构体会拉长全部调用点且无行为收益，按管线惯例放行。
#[allow(clippy::too_many_arguments)]
fn run_host_input(
    stop: Arc<AtomicBool>,
    session_stop: Arc<AtomicBool>,
    last_seen: Arc<AtomicU64>,
    socket: Arc<UdpSocket>,
    ctx: SessionContext,
    peer: &str,
    tx: &async_channel::Sender<UiMessage>,
    // v0.7.1 鼠标漂移修复：采集显示器矩形（虚拟桌面坐标）。None = 未解析
    // （枚举失败等）→ 注入退回主显示器路径（单主屏等价）。
    monitor_rect: Option<(i32, i32, u32, u32)>,
) -> Result<()> {
    // v0.7.1 鼠标卡顿修复：输入线程最高优先——主机采集/编码吃满 CPU 时，
    // 调度抖动不再表现为鼠标迟滞（本线程绝大多数时间阻塞在收包上）。
    raise_thread_priority(ThreadPriority::Input);
    let expected_peer = peer
        .parse::<std::net::SocketAddr>()
        .map_err(|e| HermitixError::Protocol(format!("非法对端地址 {peer}: {e}")))?;
    let mut receiver = SecureInputReceiver::detached(ctx.clone());
    // M4-C：凭证登录通道（Client → Host 凭证 / Host → Client 回执），
    // 与输入分发循环共用同一 socket，方向密钥域天然隔离。
    let mut cred_rx = SecureCredentialReceiver::detached(ctx.clone(), CredFlow::Credential);
    // v0.7.1 远程登录卡死修复：回执发送器入 Arc<Mutex>——登录校验改短命线程
    // 异步执行（LogonUserW + tscon 可达数秒，同步执行会阻塞输入分发循环超过
    // PEER_STALE_MS，存活时钟停刷新，被对端存活检测误判掉线而拆掉正在登录的
    // 会话）；校验线程与本循环共用这把锁，seq 严格递增语义不变。
    let result_tx = Arc::new(std::sync::Mutex::new(SecureCredentialSender::shared(
        socket.clone(),
        ctx.clone(),
        CredFlow::Result,
    )));
    // M4-E：显示模式切换通道（Client → Host 请求 / Host → Client 回执）。
    let mut disp_rx = SecureDisplayReceiver::detached(ctx.clone(), DisplayFlow::Mode);
    let mut disp_result_tx =
        SecureDisplaySender::shared(socket.clone(), ctx.clone(), DisplayFlow::Result);
    // R3 一键重启通道（Client → Host 指令 / Host → Client 回执），
    // 回执发送器入 Arc<Mutex>（与凭证回执同范式：先回执后执行期间循环仍要收发）。
    let mut cmd_rx = SecureCommandReceiver::detached(ctx.clone(), CommandFlow::Command);
    let cmd_result_tx = Arc::new(std::sync::Mutex::new(SecureCommandSender::shared(
        socket.clone(),
        ctx.clone(),
        CommandFlow::Result,
    )));
    let mut injector = Injector::new()?;
    // v0.7.1：归一化坐标按采集显示器矩形注入（多显示器/副屏采集落点修正）。
    injector.set_capture_rect(monitor_rect);
    if let Some((x, y, w, h)) = monitor_rect {
        let _ = tx.send_blocking(UiMessage::Status(format!(
            "输入映射基准：采集显示器矩形 ({x}, {y}) {w}×{h}"
        )));
    }
    socket
        .set_read_timeout(Some(Duration::from_millis(DISPATCH_TIMEOUT_MS)))
        .map_err(|e| HermitixError::Network(e.to_string()))?;
    let _ = tx.send_blocking(UiMessage::Status("输入注入已就绪（单端口）".into()));
    // M4-E：会话建立即回报当前显示模式与显示器清单（客户端下拉初始值）。
    let init_report = crate::display::current_display_report();
    let _ = tx.send_blocking(UiMessage::DisplayReport(init_report.clone()));
    if let Err(e) = disp_result_tx.send_report(&init_report, peer) {
        let _ = tx.send_blocking(UiMessage::Error(format!("显示模式快照回报失败: {e}")));
    }
    let mut buf = vec![0u8; 8192];
    while !stop.load(Ordering::Relaxed) && !session_stop.load(Ordering::Relaxed) {
        let (n, from) = match socket.recv_from(&mut buf) {
            Ok(v) => v,
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(e) => return Err(HermitixError::Network(format!("接收加密输入失败: {e}"))),
        };
        // 仅当前对端且 AEAD 认证通过的输入包刷新存活时钟；旧会话尾巴、
        // 其他来源的噪声包不能阻止超时回收。
        if from != expected_peer {
            continue;
        }
        // M4-C：凭证包优先于输入包判定（AEAD 认证 + seq 严格递增；
        // 非本报文方向的包在 feed_packet 内即被拒绝，喂错方向无害）。
        if let Some(pkt) = cred_rx.feed_packet(&buf[..n]) {
            last_seen.store(now_millis(), Ordering::Relaxed);
            if let CredPacket::Credential(cred) = pkt {
                let _ = tx.send_blocking(UiMessage::Status(format!(
                    "收到凭证登录请求（{}），正在主机本地校验…",
                    cred.user
                )));
                // v0.7.1 远程登录卡死修复：LogonUserW + tscon 可能耗时数秒
                // （域控解析/会话切换）——同步执行会阻塞本分发循环超过
                // PEER_STALE_MS（8s），存活时钟停刷新，被对端存活检测误判
                // 掉线而拆掉正在登录的会话（用户观感即「远程登录卡死」）。
                // 改短命线程执行：输入循环继续收发（keepalive/鼠标事件
                // 不卡），凭证仅在线程栈内存留存，不落盘。
                let tx_login = tx.clone();
                let peer_login = peer.to_string();
                let result_tx_login = result_tx.clone();
                match std::thread::Builder::new()
                    .name("host-auth".into())
                    .spawn(move || {
                        let report = crate::winsession::attempt_host_login(&cred);
                        let _ = tx_login.send_blocking(UiMessage::Status(format!(
                            "凭证{}：{}",
                            report.outcome.label(),
                            report.detail
                        )));
                        // 主机侧同样落一条结构化日志（诊断可查），并回执客户端。
                        let _ = tx_login.send_blocking(UiMessage::LoginReport(report.clone()));
                        let mut sender = result_tx_login
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        if let Err(e) = sender.send_report(&report, &peer_login) {
                            let _ = tx_login.send_blocking(UiMessage::Error(format!(
                                "凭证回执发送失败: {e}"
                            )));
                        }
                    }) {
                    Ok(_) => {}
                    Err(e) => {
                        // 线程启动失败：不同步阻塞重试，直接以 Unsupported 回执
                        // 告知客户端（UI 侧不计口令错误，退还尝试次数）。
                        let report = LoginReport::new(
                            LoginOutcome::Unsupported,
                            format!("主机校验线程启动失败（{e}）——请重新发送凭证登录"),
                        );
                        let _ = tx.send_blocking(UiMessage::Error(format!(
                            "凭证校验线程启动失败: {e}"
                        )));
                        let mut sender = result_tx
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        if let Err(e) = sender.send_report(&report, peer) {
                            let _ = tx.send_blocking(UiMessage::Error(format!(
                                "凭证回执发送失败: {e}"
                            )));
                        }
                    }
                }
            }
            continue; // 凭证/回执包不算输入事件
        }
        // M4-E：显示模式切换请求（优先于输入包判定；错误方向/认证失败在 feed 内拒绝）。
        if let Some(pkt) = disp_rx.feed_packet(&buf[..n]) {
            last_seen.store(now_millis(), Ordering::Relaxed);
            if let DisplayPacket::Mode(mode) = pkt {
                let _ = tx.send_blocking(UiMessage::Status(format!(
                    "收到显示模式切换请求：{} —— 执行中…",
                    mode.label()
                )));
                let report = crate::display::apply_display_mode(mode);
                let _ = tx.send_blocking(UiMessage::Status(format!(
                    "显示模式切换{}：{}",
                    if report.applied { "成功" } else { "未应用" },
                    report.detail
                )));
                // 主机侧留痕 + 回执客户端。
                let _ = tx.send_blocking(UiMessage::DisplayReport(report.clone()));
                if let Err(e) = disp_result_tx.send_report(&report, peer) {
                    let _ = tx.send_blocking(UiMessage::Error(format!(
                        "显示模式回执发送失败: {e}"
                    )));
                }
            }
            continue; // 显示模式包不算输入事件
        }
        // R3 一键重启指令（优先于输入包判定；错误方向/认证失败在 feed 内拒绝）。
        if let Some(pkt) = cmd_rx.feed_packet(&buf[..n]) {
            last_seen.store(now_millis(), Ordering::Relaxed);
            if let Some(&cmd) = pkt.command() {
                tracing::info!(peer = %peer, "R3：收到一键重启指令");
                let _ = tx.send_blocking(UiMessage::Status(
                    "收到主机重启指令——先回执后执行（会话将断开，客户端自动重连）".into(),
                ));
                // 回执先行：重启一旦执行进程即退出，再无发送机会。
                let accepted = HostCommandReport::new(
                    HostCommandOutcome::Accepted,
                    "被控端正在重启",
                );
                {
                    let mut sender = cmd_result_tx
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if let Err(e) = sender.send_report(&accepted, peer) {
                        tracing::warn!("R3：重启回执发送失败: {e}");
                    }
                }
                // 执行（阻塞在系统调用内；成功即不返回）。
                let report = crate::hostcmd::execute(cmd);
                // 走到这里 = 重启失败，把失败原因回给客户端。
                let _ = tx.send_blocking(UiMessage::HostCommandReport(report.clone()));
                let mut sender = cmd_result_tx
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let _ = sender.send_report(&report, peer);
            }
            continue; // 指令包不算输入事件
        }
        if let Some(event) = receiver.feed_packet(&buf[..n]) {
            last_seen.store(now_millis(), Ordering::Relaxed);
            if let Err(e) = injector.apply(&event) {
                // v0.6 按键映射（修 A6）：注入失败（未知键名/不支持组合）经
                // Nack 回执告知客户端——用户配错映射不再静默「按键没反应」。
                // seq 取本包线序号（feed_packet 成功后 last_seq 即指向它）。
                let _ = tx.send_blocking(UiMessage::Error(format!("注入失败: {e}")));
                if let Some(seq) = receiver.last_packet_seq() {
                    let mut sender = SecureNackSender::shared(socket.clone(), ctx.clone());
                    if let Err(ne) = sender.send_nack(seq, &e.to_string(), peer) {
                        let _ = tx.send_blocking(UiMessage::Error(format!("输入回执发送失败: {ne}")));
                    }
                }
            }
        }
    }
    Ok(())
}

fn hex4(b: [u8; 4]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Host 音频采集线程：WASAPI loopback（系统混音）→ 定长 10ms PCM → 加密分片发送。
/// read_frame 返回 None = 当前无音频活动（静默期不上传，省带宽；Client 侧补静音）。
fn run_host_audio(
    stop: Arc<AtomicBool>,
    session_stop: Arc<AtomicBool>,
    socket: Arc<UdpSocket>,
    target: &str,
    ctx: SessionContext,
    tx: &async_channel::Sender<UiMessage>,
    audio_on: Arc<AtomicBool>,
) -> Result<()> {
    let mut capturer = AudioCapturer::new()?;
    let fmt = capturer.device_format();
    let _ = tx.send_blocking(UiMessage::AudioStatus(format!(
        "音频采集中（loopback {}Hz {}ch，48k 立体声 i16/10ms）",
        fmt.sample_rate, fmt.channels
    )));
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
                let _ = tx.send_blocking(UiMessage::Error(format!("音频采集失败: {e}")));
                break;
            }
        }
        if last_stat.elapsed() >= Duration::from_secs(1) {
            let f = frames as f64 / last_stat.elapsed().as_secs_f64();
            let _ = tx.send_blocking(UiMessage::AudioStatus(format!("音频推送 {f:.1} fps")));
            last_stat = Instant::now();
            frames = 0;
        }
        // 节奏控制：一帧 10ms；读耗时超过则立即继续（追帧）。
        let used = t0.elapsed();
        if used < AUDIO_TICK {
            std::thread::sleep(AUDIO_TICK - used);
        }
    }
    Ok(())
}

/// Client 音频播放线程：抖动缓冲 pop → WASAPI 渲染（独立 10ms 节奏）。
/// 欠载/未起播时写静音，保持设备时钟连续；音量由 UI 经 AtomicU32 实时调整。
fn run_client_audio(
    stop: Arc<AtomicBool>,
    session_done: Arc<AtomicBool>,
    jitter: Arc<Mutex<AudioJitterBuffer>>,
    volume: Arc<AtomicU32>,
    tx: &async_channel::Sender<UiMessage>,
    audio_on: Arc<AtomicBool>,
    jitter_frames: Arc<AtomicU32>,
) -> Result<()> {
    let mut player = AudioPlayer::new()?;
    let _ = tx.send_blocking(UiMessage::AudioStatus("音频播放中（默认输出设备）".into()));
    let silence = vec![0i16; AUDIO_FRAME_SAMPLES];
    let mut last_level = Instant::now();
    while !stop.load(Ordering::Relaxed) && !session_done.load(Ordering::Relaxed) {
        let t0 = Instant::now();
        let gain = f32::from_bits(volume.load(Ordering::Relaxed));
        let frame = {
            let mut jb = jitter
                .lock()
                .map_err(|_| HermitixError::Protocol("音频抖动缓冲锁被污染".into()))?;
            jb.set_prefill_frames(jitter_frames.load(Ordering::Relaxed) as usize);
            if !audio_on.load(Ordering::Relaxed) {
                // 关闭期间：不消费缓冲（防清空）、写静音保设备时钟连续。
                None
            } else {
                jb.pop()
            }
        };
        if let Err(e) = player.write_frame(&frame.unwrap_or_else(|| silence.clone()), gain) {
            let _ = tx.send_blocking(UiMessage::Error(format!("音频播放失败: {e}")));
            break;
        }
        if last_level.elapsed() >= Duration::from_millis(500) {
            let level = jitter.lock().map(|g| g.level_ms()).unwrap_or(0);
            let _ = tx.send_blocking(UiMessage::AudioLevel(level));
            last_level = Instant::now();
        }
        let used = t0.elapsed();
        if used < AUDIO_TICK {
            std::thread::sleep(AUDIO_TICK - used);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R1 P1：HDR 桌面实况文案——开启时如实注明编码链仍是 SDR 8bit（P2 前
    /// 探测只显式化状态，不改变编码行为），关闭时简洁陈述。
    #[test]
    fn hdr_line_states_encoding_chain_remains_sdr() {
        // HDR 桌面但编码链为 SDR（客户端不支持/协议未到 v2/用户选 8bit 档/
        // 本机无 HEVC 编码器）：如实注明，不谎报画面 HDR。
        assert_eq!(hdr_line(true, false), "HDR 桌面：开启（编码链 SDR 8bit）");
        // HDR 链：P2 起真实状态。
        assert_eq!(hdr_line(true, true), "HDR 桌面：开启（编码链 HDR 10bit）");
        // 桌面未开 HDR：与链档位无关。
        assert_eq!(hdr_line(false, true), "HDR 桌面：关闭");
        assert_eq!(hdr_line(false, false), "HDR 桌面：关闭");
    }

    /// R1 v0.7 HDR 管线裁决：五条全满足才启用 HEVC Main10，缺一回落 H.264。
    #[test]
    fn hdr_pipeline_gate_requires_all_five_conditions() {
        // 基线：全满足 → 启用。
        assert!(hdr_pipeline_enabled(
            true,
            true,
            true,
            VideoEncoderChoice::Auto,
            true
        ));
        // 缺桌面 HDR。
        assert!(!hdr_pipeline_enabled(
            false,
            true,
            true,
            VideoEncoderChoice::Auto,
            true
        ));
        // 对端未上报 HEVC 能力位（旧客户端）：恒 SDR 链。
        assert!(!hdr_pipeline_enabled(
            true,
            false,
            true,
            VideoEncoderChoice::Auto,
            true
        ));
        // 协议未协商到 v2（旧主机/旧客户端混合）：恒 SDR 链。
        assert!(!hdr_pipeline_enabled(
            true,
            true,
            false,
            VideoEncoderChoice::Auto,
            true
        ));
        // 用户显式选 8bit 编码档（H264Hw/JpegSw）：尊重，不上 HDR。
        assert!(!hdr_pipeline_enabled(
            true,
            true,
            true,
            VideoEncoderChoice::H264Hw,
            true
        ));
        assert!(!hdr_pipeline_enabled(
            true,
            true,
            true,
            VideoEncoderChoice::JpegSw,
            true
        ));
        // 本机无 HEVC Main10 编码器：能力不具备，回落。
        assert!(!hdr_pipeline_enabled(
            true,
            true,
            true,
            VideoEncoderChoice::Auto,
            false
        ));
    }

    /// v0.4.7：accept 暂态连接重置判定——Windows ICMP 回执（10054/10053）与
    /// 超时同类容忍，其余网络错误仍致命（主机停止服务的根因修复回归）。
    #[test]
    fn accept_tolerates_transient_conn_reset_but_not_other_network_errors() {
        assert!(is_conn_reset_message("等待 HELLO 失败: 远程主机强迫关闭了一个现有的连接。 (os error 10054)"));
        assert!(is_conn_reset_message("os error 10053"));
        assert!(is_conn_reset_message("Connection reset by peer"));
        // 其他网络错误（拒绝访问/网络不可达等）不赦免——仍应致命退出修环境。
        assert!(!is_conn_reset_message("os error 10065"));
        assert!(!is_conn_reset_message("绑定 0.0.0.0:48010 失败"));
        // 超时归超时通道，不混入重置通道。
        assert!(!is_conn_reset_message("等待 ACK 失败: ... (os error 10060)"));
    }

    /// v0.4.7：回环目标判定——客户端同机自连不能抢绑主机同端口（HELLO 环回）。
    #[test]
    fn loopback_host_detection_guards_client_port_choice() {
        assert!(is_loopback_host("127.0.0.1"));
        assert!(is_loopback_host("127.8.9.9"));
        assert!(is_loopback_host("::1"));
        assert!(is_loopback_host("[::1]"));
        assert!(is_loopback_host("LocalHost"));
        assert!(!is_loopback_host("192.168.1.20"));
        assert!(!is_loopback_host("hermitix-host.local"));
        assert!(!is_loopback_host("8.8.8.8"));
    }

    /// 断线重连退避序列（会话循环重连用）：1s→2s→4s→8s 封顶，防重连风暴。
    #[test]
    fn reconnect_backoff_doubles_and_caps_at_eight_seconds() {
        assert_eq!(reconnect_backoff(1), Duration::from_secs(1));
        assert_eq!(reconnect_backoff(2), Duration::from_secs(2));
        assert_eq!(reconnect_backoff(3), Duration::from_secs(4));
        assert_eq!(reconnect_backoff(4), Duration::from_secs(8));
        assert_eq!(reconnect_backoff(5), Duration::from_secs(8));
        assert_eq!(reconnect_backoff(999), Duration::from_secs(8));
        // 超大 attempt 不 panic（saturating 语义）。
        assert_eq!(
            reconnect_backoff(u32::MAX),
            Duration::from_secs(8)
        );
    }

    /// 断线重连的确定性错误分类：配对码/互信撤销/协议/参数/配置不重试
    /// （重试不会变好）；网络类暂态错误必须可重试（会话循环据 is_permanent_error 分流）。
    #[test]
    fn permanent_error_classifies_deterministic_failures_only() {
        assert!(is_permanent_error(&HermitixError::PinMismatch));
        assert!(is_permanent_error(&HermitixError::TrustRevoked("撤销".into())));
        assert!(is_permanent_error(&HermitixError::Protocol("坏包".into())));
        assert!(is_permanent_error(&HermitixError::InvalidArgument("参数".into())));
        assert!(is_permanent_error(&HermitixError::Config("配置".into())));
        // 网络错误 = 暂态：允许退避重连。
        assert!(!is_permanent_error(&HermitixError::Network("超时".into())));
    }

    /// v0.4.0.1 清晰度/卡顿默认值回归：原生流宽（不降采样）+ 30fps + 画质 80。
    /// 这三项是被用户实测「糊/卡」逼出来的默认值修正，防止未来被无意改回。
    #[test]
    fn default_settings_favor_clarity_and_smoothness() {
        let s = VideoSettings::default();
        assert_eq!(s.stream_width, 0, "默认必须原生分辨率（1080p+ 不再降到 1280）");
        assert_eq!(s.stream_height, 0);
        assert_eq!(s.fps, 30);
        assert_eq!(s.quality, 80);
        assert_eq!(s.bitrate_kbps, 0, "码率 0 = 按分辨率与画质自动估算");
        assert_eq!(s.keyframe_secs, 1, "GOP 默认约 1 秒（v0.4.2 起不再每帧 IDR）");
        // 原生语义：任何尺寸都按原样（偶数对齐后）输出，不放宽也不缩窄。
        assert_eq!(target_size_for(1920, 1080, &s), (1920, 1080));
        assert_eq!(target_size_for(3840, 2160, &s), (3840, 2160));
        assert_eq!(target_size_for(1280, 800, &s), (1280, 800));
        // 旧版 1280 缩窄档仍在（低带宽可手动选）：
        let scaled = VideoSettings {
            stream_width: 1280,
            ..Default::default()
        };
        assert_eq!(target_size_for(1920, 1080, &scaled), (1280, 720));
    }

    /// v0.4.2 GOP 间隔换算：秒 × fps；0 秒 = 每帧 IDR；fps 缺省钳 1。
    #[test]
    fn keyframe_interval_frames_maps_seconds_to_frames() {
        assert_eq!(keyframe_interval_frames(0, 30), 1, "0 秒 = 每帧 IDR");
        assert_eq!(keyframe_interval_frames(1, 30), 30);
        assert_eq!(keyframe_interval_frames(2, 60), 120);
        assert_eq!(keyframe_interval_frames(1, 0), 1, "fps 0 钳成 1，间隔至少 1 帧");
        assert_eq!(keyframe_interval_frames(3, 15), 45);
    }

    /// v0.4.0「刷新配对码」：规范化函数是显示与校验的唯一标准——
    /// 恰 6 位 ASCII 数字（容忍首尾空白）才接受；其余长度/字符一律拒绝。
    #[test]
    fn normalize_pin6_accepts_exactly_six_digits() {
        assert_eq!(normalize_pin6("123456"), Some("123456".into()));
        assert_eq!(normalize_pin6(" 000000 "), Some("000000".into()));
        for bad in [
            "", "12345", "1234567", "12345a", "abcdef", "1234-6", "+12345", " 1234 ", "١٢٣٤٥٦",
        ] {
            assert_eq!(normalize_pin6(bad), None, "应拒绝: {bad:?}");
        }
    }

    /// set_host_pin：合法码写入后可读回；非法码拒绝且原值不被污染
    /// （刷新入口绝不允许把会话码改成空/坏值）。
    #[test]
    fn set_host_pin_writes_valid_and_rejects_invalid() {
        let rt = Runtime::new();
        assert!(rt.set_host_pin("246810").is_ok());
        assert_eq!(rt.host_pin(), "246810");
        assert!(rt.set_host_pin("abc").is_err());
        assert!(rt.set_host_pin("12345").is_err());
        assert_eq!(rt.host_pin(), "246810", "非法刷新不得覆盖现有配对码");
    }

    #[test]
    fn gpu_failure_classification_separates_environmental_from_permanent() {
        // 现场同源：DXGI 桌面复制在 RDP/锁屏/安全桌面下的拒绝访问。
        let denied = HermitixError::Capture(
            "适配器 0 输出 0 的 DuplicateOutput 失败: 拒绝访问。(0x80070005)".into(),
        );
        assert_eq!(
            classify_gpu_failure(&denied),
            GpuFailure::Environmental(
                "RDP 远程会话/锁屏/安全桌面(UAC)下桌面复制被拒——回到本地控制台会话即恢复".into()
            )
        );
        // 显卡驱动 TDR 重置/设备移除：可恢复。
        let tdr = HermitixError::Capture("D3D11 设备已移除：0x887A0005".into());
        assert_eq!(
            classify_gpu_failure(&tdr),
            GpuFailure::Environmental(
                "显卡驱动重置(TDR)/设备移除——驱动恢复后自动切回 GPU".into()
            )
        );
        // RDP 现场实测：DuplicateOutput 初始化「灾难性故障 (0x8000FFFF)」——
        // 同为环境性（回本地控制台即恢复），不得误判为永久失败。
        let catastrophic = HermitixError::Capture(
            "适配器 0 输出 0 的 DuplicateOutput 失败: 灾难性故障。(0x8000FFFF)".into(),
        );
        assert_eq!(
            classify_gpu_failure(&catastrophic),
            GpuFailure::Environmental(
                "DXGI 桌面复制在远程会话/驱动异常下初始化失败——回到本地控制台会话即恢复".into()
            )
        );
        // 枚举/设备创建失败与未知错误：永久，不自动重试。
        let enum_err = HermitixError::Capture("枚举适配器 1 失败: 找不到适配器".into());
        assert_eq!(
            classify_gpu_failure(&enum_err),
            GpuFailure::Permanent(
                "非环境性失败——请检查设置页「显卡」选择与驱动，或改用 CPU 后端".into()
            )
        );
        let unknown = HermitixError::Capture("GPU 转换器缺失".into());
        assert_eq!(
            classify_gpu_failure(&unknown),
            GpuFailure::Permanent(
                "非环境性失败——请检查设置页「显卡」选择与驱动，或改用 CPU 后端".into()
            )
        );
    }

    #[test]
    fn gpu_failure_describe_maps_environmental_to_auto_retry() {
        let denied = HermitixError::Capture("拒绝访问。(0x80070005)".into());
        let (msg, retry) = describe_gpu_failure(&denied);
        assert!(retry, "拒绝访问必须走 CPU 兜底 + 后台自动重试");
        assert!(msg.contains("CPU 推流中，后台自动重试 GPU"), "msg={msg}");
        let permanent = HermitixError::Capture("枚举适配器 0 失败".into());
        let (_, retry) = describe_gpu_failure(&permanent);
        assert!(!retry, "永久失败不得自动重试");
    }

    #[test]
    fn frame_is_uniform_detects_solid_color_without_error() {
        // 现场形态：RDP 客户端最小化/冻屏 —— 帧正常到达、无错误码，内容纯色。
        let solid = vec![0x10u8; 1280 * 720 * 4];
        assert!(frame_is_uniform(&solid));
        // 全黑（屏幕关闭同样走到这里）。
        assert!(frame_is_uniform(&vec![0u8; 640 * 360 * 4]));
        // 两种字节值（含 Alpha 差异的纯色边缘）仍算纯色（采样点 1024 处不同）。
        let mut two = vec![0x10u8; 4096 * 8];
        two[1024] = 0x11;
        assert!(frame_is_uniform(&two));
        // 真实桌面（哪怕纯色壁纸 + 光标）：三种以上值 → 非纯色。
        let mut real = vec![0x10u8; 4096 * 8];
        real[1024] = 0x22;
        real[5120] = 0x33;
        assert!(!frame_is_uniform(&real));
        // 渐变（测试帧/正常画面）→ 非纯色（缓冲区要大于采样步长，覆盖多个采样点）。
        let grad: Vec<u8> = (0..65536u32).map(|i| (i % 251) as u8).collect();
        assert!(!frame_is_uniform(&grad));
        // 空缓冲（采集失败路径）不告警。
        assert!(!frame_is_uniform(&[]));
    }

    #[test]
    fn uniform_desktop_alert_requires_persistence() {
        assert!(!uniform_desktop_alert(0));
        assert!(!uniform_desktop_alert(500));
        assert!(uniform_desktop_alert(UNIFORM_DESKTOP_ALERT_MS));
        assert!(uniform_desktop_alert(UNIFORM_DESKTOP_ALERT_MS + 1));
    }

    #[test]
    fn uniform_desktop_switch_needs_more_persistence_than_alert() {
        // 2s 只告警不改选；8s 才自动改选；阈值比告警大一档防震荡。
        assert!(!uniform_desktop_switch(UNIFORM_DESKTOP_ALERT_MS));
        assert!(!uniform_desktop_switch(UNIFORM_DESKTOP_ALERT_MS + 100));
        assert!(uniform_desktop_switch(UNIFORM_DESKTOP_SWITCH_MS));
        assert!(uniform_desktop_switch(UNIFORM_DESKTOP_SWITCH_MS + 1));
    }

    #[test]
    fn probe_verdict_requires_real_frames() {
        // 任一帧非纯色 → 通过（可提前收场，试采 ≤1 帧即过）。
        assert_eq!(probe_verdict(&[Some(false)]), GpuProbeVerdict::Pass);
        assert_eq!(
            probe_verdict(&[Some(true), Some(false)]),
            GpuProbeVerdict::Pass
        );
        // 全纯色 → 验证失败（虚拟显示驱动/输出未激活的典型形态）。
        assert_eq!(
            probe_verdict(&[Some(true), Some(true)]),
            GpuProbeVerdict::Uniform
        );
        // 静止桌面（无帧）不能证明坏：中性放行，周期质检兜底。
        assert_eq!(probe_verdict(&[None, None]), GpuProbeVerdict::Neutral);
        // 有纯色帧但其余无帧：纯色即坏，不因"静止"豁免。
        assert_eq!(
            probe_verdict(&[Some(true), None]),
            GpuProbeVerdict::Uniform
        );
        // 空序列（异常路径兜底）不判坏。
        assert_eq!(probe_verdict(&[]), GpuProbeVerdict::Neutral);
    }

    #[test]
    fn gpu_encode_stuck_ignores_static_desktop() {
        // 静止桌面：DuplicateOutput 周期性无帧（见 screen_activity 说明）——
        // 帧计数不增长，绝不误判卡死（v0.3.0 修复的核心误报场景）。
        assert!(!gpu_encode_stuck(0, 30, Duration::from_secs(600)));
        assert!(!gpu_encode_stuck(5, 30, Duration::from_secs(600)));
        // 真卡死：有帧无编码输出。
        assert!(gpu_encode_stuck(200, 30, Duration::from_secs(5)));
        // 阈值下限 90 帧：帧数不够不算。
        assert!(!gpu_encode_stuck(50, 60, Duration::from_secs(5)));
        // 时间未到 3s 也不算（刚启动/编码间歇）。
        assert!(!gpu_encode_stuck(200, 30, Duration::from_secs(2)));
        // 高 fps 下限仍是 90 帧：120fps 下 3×120=360，89 帧不算、360 帧算。
        assert!(!gpu_encode_stuck(359, 120, Duration::from_secs(4)));
        assert!(gpu_encode_stuck(360, 120, Duration::from_secs(4)));
    }

    /// v0.5.3 静止期保活帧触发判定：无活跃观看端不补发（没人看就不采）；
    /// 新观看端接入（活动更新）立即补首帧；周期重同步按 2s 间隔。
    #[test]
    #[cfg(windows)]
    fn standby_refresh_due_covers_peer_activity_and_cadence() {
        // 无活跃对端：一律不补。
        assert!(!standby_refresh_due(false, true, None));
        assert!(!standby_refresh_due(false, true, Some(Duration::from_secs(30))));
        // 活跃 + 从未补过（新会话/新观看端）：立即补。
        assert!(standby_refresh_due(true, true, None));
        // 活跃 + 期间有新活动（对端接入/keepalive 晚于上次补发）：立即补。
        assert!(standby_refresh_due(true, true, Some(Duration::from_millis(50))));
        // 活跃 + 无新活动：未到 2s 不补；到点才补（周期重同步）。
        assert!(!standby_refresh_due(true, false, Some(Duration::from_millis(1999))));
        assert!(standby_refresh_due(true, false, Some(Duration::from_secs(2))));
        assert!(standby_refresh_due(true, false, Some(Duration::from_secs(10))));
    }

    #[test]
    fn session_kind_is_readable_and_nonempty() {
        let kind = crate::winsession::session_kind();
        assert!(!kind.is_empty());
        assert!(
            kind.contains("控制台") || kind.contains("RDP") || kind.contains("安全桌面"),
            "kind={kind}"
        );
    }

    #[test]
    fn video_settings_carry_monitor_index_from_config() {
        let mut cfg = Config::default();
        assert_eq!(VideoSettings::from(&cfg).monitor_index, 0);
        cfg.capture_monitor = 2;
        let settings = VideoSettings::from(&cfg);
        assert_eq!(settings.monitor_index, 2);
        assert_eq!(settings.gpu_adapter, cfg.gpu_adapter);
    }

    #[test]
    fn video_watchdog_distinguishes_first_frame_and_playback_stall() {
        let started = Instant::now();
        assert_eq!(video_stall_reason(started, None, started, FIRST_FRAME_TIMEOUT), None);
        assert!(
            video_stall_reason(started, None, started + FIRST_FRAME_TIMEOUT, FIRST_FRAME_TIMEOUT)
                .is_some_and(|reason| reason.contains("首帧"))
        );

        let decoded = started + Duration::from_secs(2);
        assert_eq!(
            video_stall_reason(started, Some(decoded), decoded, FIRST_FRAME_TIMEOUT),
            None
        );
        assert!(
            video_stall_reason(
                started,
                Some(decoded),
                decoded + FRAME_GAP_TIMEOUT,
                FIRST_FRAME_TIMEOUT
            )
            .is_some_and(|reason| reason.contains("中断"))
        );
        // 有新解码帧后，首帧超时不能误杀正常会话。
        assert_eq!(
            video_stall_reason(started, Some(decoded), started + FIRST_FRAME_TIMEOUT, FIRST_FRAME_TIMEOUT),
            None
        );
        // v0.7.1 远程登录卡死修复：主机桌面不可见的登录窗口，首帧宽限放宽到
        // GUIDE_FIRST_FRAME_GRACE——常规 10s 超时点不再拆会话，宽限外才拆。
        assert_eq!(
            video_stall_reason(started, None, started + FIRST_FRAME_TIMEOUT, GUIDE_FIRST_FRAME_GRACE),
            None
        );
        assert!(
            video_stall_reason(started, None, started + GUIDE_FIRST_FRAME_GRACE, GUIDE_FIRST_FRAME_GRACE)
                .is_some_and(|reason| reason.contains("首帧"))
        );
    }

    /// 主机侧采集宽限（RDP 登录中主机的凭证登录报障修复第二段）：截屏被拒
    /// （Capture 类：登录界面/会话 0/桌面被占用）在宽限内可重试不拆会话——
    /// 凭证登录/桌面交还的恢复窗口内拆会话 = 用户观感「登录到一半连接断了」。
    /// 网络/协议类错误不宽限（重试不会变好）；宽限有界，超限终断。
    #[test]
    fn capture_failure_retryable_only_for_capture_errors_within_grace() {
        let capture = HermitixError::Capture("截屏失败: 拒绝访问".into());
        let network = HermitixError::Network("发送视频分片失败".into());
        let protocol = HermitixError::Protocol("尚未握手".into());
        assert!(capture_failure_retryable(&capture, Duration::from_secs(0)));
        assert!(capture_failure_retryable(
            &capture,
            CAPTURE_GRACE - Duration::from_secs(1)
        ));
        // 宽限外：照旧终断（防环境永不恢复时无限挂住会话）。
        assert!(!capture_failure_retryable(&capture, CAPTURE_GRACE));
        assert!(!capture_failure_retryable(
            &capture,
            CAPTURE_GRACE + Duration::from_secs(60)
        ));
        // 非采集类错误：即使宽限内也不重试。
        assert!(!capture_failure_retryable(&network, Duration::from_secs(0)));
        assert!(!capture_failure_retryable(&protocol, Duration::from_secs(0)));
    }

    /// 对端端口裁决（v0.9.7 报障的回归锁）：0 = 回落默认端口（与
    /// bind_port 同源，测试可能被 HT_TEST_PORT 改道）；自定义端口原样
    /// 透传——自定义端口主机的输入/凭证/keepalive 必须落在同一端口。
    #[test]
    fn session_peer_port_falls_back_only_on_zero() {
        assert_eq!(session_peer_port(0), bind_port());
        assert_eq!(session_peer_port(48011), 48011);
        assert_eq!(session_peer_port(65535), 65535);
        assert_ne!(session_peer_port(0), 0, "对端端口不得为 0");
    }

    /// 主机监听端口裁决（自定义端口主机曾「宣告 X 听 48010」的回归锁）：
    /// 自定义宣告端口原样监听；恰为默认端口时落在 bind_port（测试钩子）。
    #[test]
    fn host_listen_port_honors_custom_announcement() {
        assert_eq!(host_listen_port(48011), 48011);
        assert_eq!(host_listen_port(48010), bind_port());
        // 0（未宣告/非法）同样落默认——绝不绑临时端口让对端找不着。
        assert_eq!(host_listen_port(0), bind_port(), "0 非合法端口，落默认钩子");
    }

    #[test]
    fn stall_watchdog_paused_only_within_auth_grace() {
        // 无凭证在途：任何时刻都不暂停（常规看门狗行为）。
        assert!(!stall_watchdog_paused(false, None));
        assert!(!stall_watchdog_paused(false, Some(Duration::from_secs(0))));
        // 凭证在途且宽限内：暂停（主机 tscon 切换桌面期间采集暂停属预期）。
        assert!(stall_watchdog_paused(true, Some(Duration::from_secs(0))));
        assert!(stall_watchdog_paused(true, Some(AUTH_STALL_GRACE - Duration::from_secs(1))));
        // 宽限外：恢复看门狗（防主机真死时无限等待）。
        assert!(!stall_watchdog_paused(true, Some(AUTH_STALL_GRACE)));
        assert!(!stall_watchdog_paused(true, Some(AUTH_STALL_GRACE + Duration::from_secs(30))));
    }

    #[test]
    fn target_sizes_cover_native_scaled_custom_and_even_alignment() {
        let native = VideoSettings {
            stream_width: 0,
            stream_height: 0,
            ..Default::default()
        };
        assert_eq!(target_size_for(1921, 1081, &native), (1920, 1080));

        let scaled = VideoSettings {
            stream_width: 1280,
            stream_height: 0,
            ..Default::default()
        };
        assert_eq!(target_size_for(1920, 1080, &scaled), (1280, 720));
        // 已有尺寸小于目标宽度时不放大，沿用旧版“只缩窄”语义。
        assert_eq!(target_size_for(1024, 768, &scaled), (1024, 768));

        let custom = VideoSettings {
            stream_width: 1601,
            stream_height: 901,
            ..Default::default()
        };
        assert_eq!(target_size_for(1920, 1080, &custom), (1600, 900));
        let tiny = VideoSettings {
            stream_width: 1,
            stream_height: 1,
            ..Default::default()
        };
        assert_eq!(target_size_for(1, 1, &tiny), (2, 2));
    }

    #[test]
    fn settings_snapshot_changes_are_detected_atomically() {
        let applied = VideoSettings::default();
        let shared = Arc::new(Mutex::new(applied.clone()));
        assert!(!settings_changed(&shared, &applied));
        *shared.lock().unwrap() = VideoSettings {
            stream_width: 640,
            stream_height: 360,
            fps: 60,
            bitrate_kbps: 2000,
            ..applied.clone()
        };
        assert!(settings_changed(&shared, &applied));
    }

    /// 将测试期的数据根（TOFU 信任库 / 配置 / 日志）整体隔离到
    /// `target/runtime-ui-test-home/<pid-ms>`，避免测试改写真实用户数据。
    /// 双保险：`HERMITIX_DATA_DIR` 指到隔离目录（v0.3.2 起 trust/config/日志
    /// 全部走 paths 总闸改道），`USERPROFILE/HOME` 同指（旧版迁移路径旁路）。
    /// 2026-11-30 事故修复：此前只改了 USERPROFILE/HOME，而信任库路径实为
    /// `current_exe()` 父目录（= 测试二进制的 build/<pkg>/<hash>/out 目录），
    /// runtime 闭环测试的真实握手 trust() 会向该处写 trust.json——曾被人手
    /// 复制传播成用户设备页「预置数据」。本守卫从根上截断这条路径。
    ///
    /// TestHome 生命周期互斥锁：两条集成测试的隔离窗口不得交叠。
    /// `HERMITIX_DATA_DIR` 等是进程级环境变量——A 测试 set 后 B 测试的
    /// `TestHome::new` 立即覆盖，随后谁先 Drop 就整栈恢复成快照值，另一
    /// 测试的隔离当场失效（客户端线程的 trust() 落到真实 out 目录，正是
    /// 2026-11-30 并行污染事故的根因）。必须先于 PORT_HOOK_LOCK 获取：
    /// 两个用例都是 TestHome::new 先于 use_free_test_port 调用，顺序一致，
    /// 不成环。单测验证：单跑自动重连环测不写 out/trust.json，全量并行必写。
    #[cfg(windows)]
    static TEST_HOME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[cfg(windows)]
    struct TestHome {
        path: std::path::PathBuf,
        userprofile: Option<std::ffi::OsString>,
        home: Option<std::ffi::OsString>,
        data_dir: Option<std::ffi::OsString>,
        /// 隔离窗口锁：随结构体存活，drop 时最后释放（字段声明序保证）。
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    #[cfg(windows)]
    impl TestHome {
        fn new() -> Self {
            // 先锁后设变量：两个集成测试的 TestHome 严格串行，杜绝并行
            // 测试的 Drop 把别的测试的隔离当场拔掉（根因见 TEST_HOME_LOCK）。
            let lock = TEST_HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let path = std::path::PathBuf::from("target/runtime-ui-test-home").join(format!(
                "{}-{}",
                std::process::id(),
                now_millis()
            ));
            std::fs::create_dir_all(&path).unwrap();
            let userprofile = std::env::var_os("USERPROFILE");
            let home = std::env::var_os("HOME");
            let data_dir = std::env::var_os(hermitix_core::paths::DATA_DIR_ENV);
            // SAFETY：本测试二进制中只有看门狗测试并行运行，它不读取或修改环境。
            unsafe {
                std::env::set_var("USERPROFILE", &path);
                std::env::set_var("HOME", &path);
                std::env::set_var(hermitix_core::paths::DATA_DIR_ENV, &path);
            }
            Self {
                path,
                userprofile,
                home,
                data_dir,
                _lock: lock,
            }
        }
    }

    #[cfg(windows)]
    impl Drop for TestHome {
        fn drop(&mut self) {
            // SAFETY：与 new 相同，TEST_HOME_LOCK 保证本进程没有并发的
            // 环境变量读写（另一持锁测试阻塞在 new()，不会走到这里）。
            unsafe {
                match &self.userprofile {
                    Some(value) => std::env::set_var("USERPROFILE", value),
                    None => std::env::remove_var("USERPROFILE"),
                }
                match &self.home {
                    Some(value) => std::env::set_var("HOME", value),
                    None => std::env::remove_var("HOME"),
                }
                match &self.data_dir {
                    Some(value) => std::env::set_var(hermitix_core::paths::DATA_DIR_ENV, value),
                    None => std::env::remove_var(hermitix_core::paths::DATA_DIR_ENV),
                }
            }
            let _ = std::fs::remove_dir_all(&self.path);
            // 收尾两层空壳：`target/runtime-ui-test-home` 与 `target/`（cargo 把
            // 测试二进制的 cwd 设在包目录，隔离根因此落在 crates/<pkg>/target/，
            // 与 workspace 的 target/ 无关，也不在 .gitignore 的 /target/ 范围）。
            // remove_dir 仅空目录成功——并行用例的在途目录天然保护，互不干扰。
            let mut shell = self.path.parent().map(std::path::Path::to_path_buf);
            while let Some(dir) = shell {
                if std::fs::remove_dir(&dir).is_err() {
                    break;
                }
                shell = dir.parent().map(std::path::Path::to_path_buf);
            }
        }
    }

    #[cfg(windows)]
    /// HT_TEST_PORT 是进程级环境变量：两条集成测试必须串行设置/使用，
    /// 否则并行测试会互相覆盖端口（cargo test 默认多线程）。
    static PORT_HOOK_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[cfg(windows)]
    /// 为集成测试分配空闲端口并写入 HT_TEST_PORT（生产构建不含此钩子，
    /// 单端口 48010 约定不变）。返回（串行守卫, 端口）：守卫随测试结束释放；
    /// 端口仅用于 DeviceInfo 展示一致性。取代旧「48010 被占即跳过」——
    /// 本机跑 Sunshine 等占用 48010 时，两条 Runtime 闭环回归仍真实执行。
    fn use_free_test_port() -> (std::sync::MutexGuard<'static, ()>, u16) {
        let guard = PORT_HOOK_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let port = std::net::UdpSocket::bind("0.0.0.0:0")
            .and_then(|s| s.local_addr())
            .map(|a| a.port())
            .expect("无法分配空闲测试端口");
        std::env::set_var("HT_TEST_PORT", port.to_string());
        (guard, port)
    }

    // ---- v0.4.3 互信机制测试辅助：单进程内的「两台机器」 ----

    /// 生成一把随机长期身份私钥（32 字节原始 X25519 私钥，可写 identity.key）。
    fn generate_identity_bytes() -> [u8; 32] {
        hermitix_crypto::IdentityKeypair::generate()
            .expect("生成测试身份失败")
            .secret_bytes()
    }

    /// 读取隔离数据根当前的 identity.key。
    fn read_identity_bytes() -> [u8; 32] {
        let bytes = std::fs::read(hermitix_core::paths::identity_path())
            .expect("读取 identity.key 失败");
        assert_eq!(bytes.len(), 32, "identity.key 应为 32 字节私钥");
        let mut key = [0u8; 32];
        key.copy_from_slice(&bytes);
        key
    }

    /// 把指定私钥写进隔离数据根的 identity.key。
    ///
    /// **为什么需要**：集成测试的客户端与主机在同一进程同一数据根——
    /// 二者天然共享一份 identity.key（同安装=同身份，这是生产正确语义），
    /// 但单进程里会让两侧信任条目键相同、互相覆盖名字，`has_mutual_named`
    /// 判据失效。生产环境两台机器天然持有不同身份；测试里显式分染：
    /// 主机线程启动时加载一次身份（见 start_host），测试在主机就绪后
    /// 换写客户端身份，两角色即可持有不同长期密钥。
    fn write_identity_bytes(key: &[u8; 32]) {
        let path = hermitix_core::paths::identity_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        std::fs::write(&path, key).expect("写入测试身份失败");
    }

    /// 等信任库出现 count 条 Mutual 记录（两侧 accept/connect 各自异步落账，
    /// 且共享同一 trust.json 的两次 save 有先后——先握手指纹条目到齐再断言，
    /// 消除「先写者整文件覆盖后写者」的竞态窗口）。
    fn wait_for_mutual_entries(count: usize, timeout: Duration) -> usize {
        let deadline = Instant::now() + timeout;
        loop {
            let n = TrustStore::load()
                .entries()
                .into_iter()
                .filter(|(_, t)| t.is_mutual())
                .count();
            if n >= count {
                return n;
            }
            assert!(
                Instant::now() < deadline,
                "等待 {count} 条 Mutual 记录超时，当前 {n}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// 等待并命中首个满足条件的阶段消息；等待期间产生的旧帧会被消费掉
    /// （断线静默期后排空积压帧，避免把第一段会话的尾巴误判为第二段）。
    fn wait_for_phase(
        rx: &async_channel::Receiver<UiMessage>,
        label: &str,
        timeout: Duration,
        phases: &mut Vec<Phase>,
        hit: impl Fn(&Phase) -> bool,
    ) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "{label} 超时；阶段序列：{phases:?}");
            match rx.try_recv() {
                Ok(UiMessage::Phase(p)) => {
                    let matched = hit(&p);
                    phases.push(p);
                    if matched {
                        return true;
                    }
                }
                Ok(UiMessage::Failed(kind, message)) => {
                    panic!("{label} 运行失败：{kind:?} {message}；阶段序列：{phases:?}")
                }
                Ok(UiMessage::Status(message)) | Ok(UiMessage::Error(message)) => {
                    phases.push(Phase::Connecting {
                        target: format!("(status) {message}"),
                    });
                }
                // 其余消息（含第一段会话积压的 Frame）在静默期等待中被消费掉。
                Ok(_) => {}
                Err(async_channel::TryRecvError::Empty) => {
                    std::thread::sleep(Duration::from_millis(20).min(remaining));
                }
                Err(e) => panic!("{label} 消息通道关闭：{e}；阶段序列：{phases:?}"),
            }
        }
    }

    fn next_ui_frame(
        rx: &async_channel::Receiver<UiMessage>,
        label: &str,
        timeout: Duration,
        expected_size: Option<(u32, u32)>,
        phases: &mut Vec<Phase>,
    ) -> (u64, Vec<u8>, u32, u32) {
        let deadline = Instant::now() + timeout;
        let mut messages = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "{label} 超时；消息：{messages:?}");
            match rx.try_recv() {
                Ok(UiMessage::Frame(id, bytes, w, h)) => {
                    assert!(w >= 2 && h >= 2, "{label} 尺寸异常：{w}x{h}");
                    assert_eq!(bytes.len(), (w * h * 4) as usize, "{label} BGRA 长度错误");
                    assert!(
                        bytes.as_chunks::<4>().0.iter().any(|px| px[..3] != [0, 0, 0]),
                        "{label} 收到全黑 RGB 帧"
                    );
                    if expected_size.is_none_or(|expected| expected == (w, h)) {
                        return (id, bytes, w, h);
                    }
                }
                Ok(UiMessage::Failed(kind, message)) => {
                    panic!("{label} 运行失败：{kind:?} {message}；消息：{messages:?}")
                }
                Ok(UiMessage::Status(message)) | Ok(UiMessage::Error(message)) => {
                    messages.push(message);
                }
                Ok(UiMessage::Phase(p)) => phases.push(p),
                Ok(_) => {}
                Err(async_channel::TryRecvError::Empty) => {
                    std::thread::sleep(Duration::from_millis(20).min(remaining));
                }
                Err(e) => panic!("{label} 消息通道关闭：{e}；消息：{messages:?}"),
            }
        }
    }

    /// 等主机侧 `UiMessage::Pin`：Pin 由捕获线程在 48010 绑定成功后发出，
    /// 因此可作为「主机端口就绪」的信号（v0.3.7 起主机不再推送本机预览帧）。
    /// 若端口被其他实例占用导致运行失败，同样快速失败。
    fn next_ui_pin(
        rx: &async_channel::Receiver<UiMessage>,
        label: &str,
        timeout: Duration,
        messages: &mut Vec<String>,
    ) -> String {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "{label} 超时；消息：{messages:?}");
            match rx.try_recv() {
                Ok(UiMessage::Pin(pin)) => {
                    assert!(!pin.is_empty(), "{label} PIN 为空");
                    return pin;
                }
                Ok(UiMessage::Failed(kind, message)) => {
                    panic!("{label} 运行失败：{kind:?} {message}；消息：{messages:?}")
                }
                Ok(UiMessage::Status(message)) | Ok(UiMessage::Error(message)) => {
                    messages.push(message);
                }
                Ok(_) => {}
                Err(async_channel::TryRecvError::Empty) => {
                    std::thread::sleep(Duration::from_millis(20).min(remaining));
                }
                Err(e) => panic!("{label} 消息通道关闭：{e}；消息：{messages:?}"),
            }
        }
    }

    /// 真实 Runtime 闭环：客户端首帧必须形成可渲染 UI 帧（v0.3.7：主机页不再本机预览）。
    #[cfg(windows)]
    #[test]
    fn runtime_ui_messages_deliver_client_first_frame() {
        let _home = TestHome::new();
        let (_port_guard, test_port) = use_free_test_port();
        let (host_tx, host_rx) = async_channel::unbounded();
        let (client_tx, client_rx) = async_channel::unbounded();
        let mut host = Runtime::new();
        let device = DeviceInfo {
            id: "runtime-host".into(),
            name: "runtime-host".into(),
            addr: "127.0.0.1".into(),
            port: test_port,
            caps: String::new(),
            last_seen: 0,
        };
        // 故意选择不存在的 DXGI 适配器：远端首帧必须来自自动 CPU 回退，
        // 不能因用户选错 GPU 或 GPU 初始化失败而只剩握手和黑屏。
        let settings = VideoSettings {
            capture_backend: CaptureBackend::Gpu,
            gpu_adapter: u32::MAX,
            fps: 30,
            quality: 80,
            ..VideoSettings::default()
        };
        host.start_host(host_tx, device, settings, "246810", false)
            .unwrap();
        // 主机页只应产出 PIN / 状态等 UI 消息（v0.3.7 起不再推送本机预览帧）；
        // 等 Pin 同时证明 48010 已绑定——否则客户端 bind_preferred 可能抢走端口。
        // 时限放宽到 15s：全量门禁与本机常驻捕获进程并发时，主机端口就绪会抖。
        let _host_pin = next_ui_pin(
            &host_rx,
            "主机 Pin（等待 48010 就绪）",
            Duration::from_secs(15),
            &mut Vec::new(),
        );

        let mut client = Runtime::new();
        client
            .start_client(
                client_tx,
                "127.0.0.1",
                0,
                "runtime-host",
                "246810",
                false,
                "runtime-client",
                8,
            )
            .unwrap();
        let (_, _, cw, ch) = next_ui_frame(
            &client_rx,
            "GPU 回退后的客户端首帧",
            Duration::from_secs(45),
            None,
            &mut Vec::new(),
        );
        eprintln!("Runtime UI 闭环：GPU 回退后客户端首帧 {cw}x{ch}");

        // 同一个 Client 不重建、不重新握手；主机热应用精确分辨率/fps/码率。
        host.set_video_settings(VideoSettings {
            capture_backend: CaptureBackend::Cpu,
            video_encoder: VideoEncoderChoice::Auto,
            screen_mode: ScreenMode::PrimaryOnly,
            gpu_adapter: 0,
            monitor_index: 0,
            stream_width: 640,
            stream_height: 360,
            fps: 15,
            quality: 75,
            bitrate_kbps: 2000,
            keyframe_secs: 1,
        });
        let (_, _, rw, rh) = next_ui_frame(
            &client_rx,
            "热更新后的客户端帧",
            Duration::from_secs(45),
            Some((640, 360)),
            &mut Vec::new(),
        );
        assert_eq!((rw, rh), (640, 360));
        eprintln!("Runtime 热更新闭环：原客户端不断线收到 {rw}x{rh}");

        client.stop();
        host.stop();
    }

    /// 真实 Runtime 回归：观看中断线后，同一个 Client Runtime 不重建、
    /// 不重新调用 start_client，自动重新握手并恢复可渲染画面；
    /// 手动 stop 后立即停止重连，不再产出画面或重连阶段。
    #[cfg(windows)]
    #[test]
    fn runtime_client_auto_reconnects_after_watching_session_breaks() {
        let _home = TestHome::new();
        let (_port_guard, test_port) = use_free_test_port();
        let mk_device = |name: &str| DeviceInfo {
            id: name.into(),
            name: name.into(),
            addr: "127.0.0.1".into(),
            port: test_port,
            caps: String::new(),
            last_seen: 0,
        };
        let settings = VideoSettings {
            capture_backend: CaptureBackend::Cpu,
            gpu_adapter: 0,
            fps: 20,
            quality: 70,
            ..VideoSettings::default()
        };

        // 主机与客户端分染长期身份（单进程集成测试需要；生产天然分离）。
        let (host_tx, host_rx) = async_channel::unbounded();
        let mut host = Runtime::new();
        host.start_host(host_tx, mk_device("runtime-host-a"), settings.clone(), "135790", false)
            .unwrap();
        // 等主机侧 Pin：Pin 在 48010 绑定成功后由捕获线程发出，证明端口就绪
        //（否则客户端 bind_preferred 会抢走端口，客户端 HELLO 发回自己，
        // 被判「非法握手响应」）。v0.3.7 起主机不再推送本机预览帧。
        let _ = next_ui_pin(
            &host_rx,
            "主机 Pin（等待 48010 就绪）",
            Duration::from_secs(15),
            &mut Vec::new(),
        );
        let host_identity = read_identity_bytes(); // 主机线程已一次加载完成
        let client_identity = generate_identity_bytes();
        write_identity_bytes(&client_identity); // 客户端之后拿到另一把

        let (client_tx, client_rx) = async_channel::unbounded();
        let mut client = Runtime::new();
        client
            .start_client(
                client_tx,
                "127.0.0.1",
                0,
                "runtime-host-a",
                "135790",
                false,
                "runtime-client",
                8,
            )
            .unwrap();
        // 第一段会话必须先真正看到画面：区分“已观看后断线”（无限自动重连）
        // 与“黑屏中失败”（一次性上报）的重连语义。
        let _ = next_ui_frame(
            &client_rx,
            "重连前首帧",
            Duration::from_secs(45),
            None,
            &mut Vec::new(),
        );
        // 首段 PIN 配对后，两侧互信账本各落一条 Mutual（主机认客户端 /
        // 客户端认主机）。到齐再往下走，躲开共享 trust.json 的写盘竞态。
        wait_for_mutual_entries(2, Duration::from_secs(10));

        // 中断当前观看会话：主机下线。客户端不重建 Runtime、不重新 connect。
        host.stop();

        // 新主机上线，且**配对码故意换成另一个**（246802）——客户端重连请求的
        // 仍是旧码 135790。v0.4.3 互信机制：主机身份按 identity.key 跨重启稳定
        // （与下线主机同一份私钥），首段会话双方已互落 Mutual，重连走免 PIN
        // 快速通道——配对码不同也应重连成功。
        write_identity_bytes(&host_identity); // 主机重启：换回主机身份再启动
        let (host2_tx, host2_rx) = async_channel::unbounded();
        let mut host2 = Runtime::new();
        host2
            .start_host(host2_tx, mk_device("runtime-host-a"), settings, "246802", false)
            .unwrap();
        let _ = next_ui_pin(
            &host2_rx,
            "第二台主机 Pin（等待重连目标就绪）",
            Duration::from_secs(15),
            &mut Vec::new(),
        );
        write_identity_bytes(&client_identity); // 客户端重连时其身份必须与首段一致

        // 等待自动重连阶段：12s 无帧判定 + 1s 退避后才出现；等待期间第一段
        // 会话积压的旧帧被消费掉，不会把断线前的尾巴误判为重连后的画面。
        let mut phases = Vec::new();
        let reconnecting = wait_for_phase(
            &client_rx,
            "自动重连阶段",
            Duration::from_secs(40),
            &mut phases,
            |p| matches!(p, Phase::Reconnecting { .. }),
        );
        assert!(reconnecting, "未观察到自动重连阶段，阶段序列：{phases:?}");

        // 重连成功后的第二段会话帧。
        let (_, _, rw, rh) = next_ui_frame(
            &client_rx,
            "自动重连后的首帧",
            Duration::from_secs(40),
            None,
            &mut phases,
        );
        eprintln!("Runtime 自动重连闭环：重连后恢复 {rw}x{rh} 画面");

        // 手动断开：stop 后不得再有画面或重连阶段产出。
        // 先排空停机前会话仍在产出的积压帧（那是合法的在途帧，不是泄漏），
        // 再 stop（join 全部线程 → 通道自此冻结），停机后的残留才等于泄漏。
        while client_rx.try_recv().is_ok() {}
        client.stop();
        let mut saw_frame_after_stop = false;
        let mut saw_reconnect_after_stop = false;
        while let Ok(msg) = client_rx.try_recv() {
            match msg {
                UiMessage::Frame(..) => saw_frame_after_stop = true,
                UiMessage::Phase(Phase::Reconnecting { .. }) => saw_reconnect_after_stop = true,
                _ => {}
            }
        }
        assert!(!saw_frame_after_stop, "手动断开后仍产出画面");
        assert!(!saw_reconnect_after_stop, "手动断开后仍继续重连");
        host2.stop();
    }

    /// v0.4.3 互信机制回归：主机侧撤销对客户端的互信后，客户端重连：
    /// ① 快速通道请求被主机的信任门拒绝（记录已不在库）；
    /// ② 自动回落 PIN 路径，但主机已轮换配对码 → PinMismatch；
    /// ③ 因客户端原本申请了快速通道，错误升级为「重新配对」文案
    ///     （FailKind::RePair，永久错误不再无限重连）。
    /// 端到端证明 G-4「免验通道使用过期码」的修复闭环。
    #[cfg(windows)]
    #[test]
    fn runtime_mutual_revoked_on_host_reports_reapair_message() {
        let _home = TestHome::new();
        let (_port_guard, test_port) = use_free_test_port();
        let mk_device = |name: &str| DeviceInfo {
            id: name.into(),
            name: name.into(),
            addr: "127.0.0.1".into(),
            port: test_port,
            caps: String::new(),
            last_seen: 0,
        };
        let settings = VideoSettings {
            capture_backend: CaptureBackend::Cpu,
            gpu_adapter: 0,
            fps: 20,
            quality: 70,
            ..VideoSettings::default()
        };

        let (host_tx, host_rx) = async_channel::unbounded();
        let mut host = Runtime::new();
        host.start_host(host_tx, mk_device("runtime-host-a"), settings.clone(), "135790", false)
            .unwrap();
        let _ = next_ui_pin(
            &host_rx,
            "主机 Pin（等待端口就绪）",
            Duration::from_secs(15),
            &mut Vec::new(),
        );
        let host_identity = read_identity_bytes();
        let client_identity = generate_identity_bytes();
        write_identity_bytes(&client_identity); // 客户端持有另一把长期身份

        let (client_tx, client_rx) = async_channel::unbounded();
        let mut client = Runtime::new();
        client
            .start_client(
                client_tx,
                "127.0.0.1",
                0,
                "runtime-host-a",
                "135790",
                false,
                "runtime-client",
                8,
            )
            .unwrap();
        let _ = next_ui_frame(
            &client_rx,
            "撤销前首帧",
            Duration::from_secs(45),
            None,
            &mut Vec::new(),
        );
        wait_for_mutual_entries(2, Duration::from_secs(10));

        // 主机下线后，主机侧撤销对客户端的互信记录——只删主机为客户端写的
        // 那条（按客户端公钥指纹），客户端侧「认主机」的记录不动，
        // 因此客户端重连时仍会申请快速通道（UX 判据成立）。
        host.stop();
        let client_pub = hermitix_crypto::IdentityKeypair::from_bytes(client_identity)
            .public_bytes();
        let client_fp = TrustStore::fingerprint(&client_pub);
        let mut store = TrustStore::load();
        assert!(
            store.untrust(&client_fp).expect("撤销互信记录失败"),
            "首段会话后应存在该客户端的互信记录"
        );
        drop(store);

        // 新主机上线并轮换配对码：信任门不认得这个客户端公钥（已撤销）。
        write_identity_bytes(&host_identity); // 主机重启：换回主机身份
        let (host2_tx, host2_rx) = async_channel::unbounded();
        let mut host2 = Runtime::new();
        host2
            .start_host(host2_tx, mk_device("runtime-host-a"), settings, "246802", false)
            .unwrap();
        let _ = next_ui_pin(
            &host2_rx,
            "第二台主机 Pin",
            Duration::from_secs(15),
            &mut Vec::new(),
        );
        write_identity_bytes(&client_identity); // 客户端重连时其身份必须与首段一致

        // 12s 无帧判定 + 退避 → 重连请求被拒 → 永久错误立即上报 Failed。
        // （若修复缺失：要么无限重连不到点，要么误报「配对码不匹配」。）
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut trails = Vec::new();
        let (kind, message) = loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "未等到失败上报；轨迹：{trails:?}");
            match client_rx.try_recv() {
                Ok(UiMessage::Failed(kind, message)) => break (kind, message),
                Ok(UiMessage::Phase(p)) => trails.push(format!("{p:?}")),
                Ok(UiMessage::Status(s)) | Ok(UiMessage::Error(s)) => {
                    trails.push(format!("status: {s}"))
                }
                Ok(_) => {}
                Err(async_channel::TryRecvError::Empty) => {
                    std::thread::sleep(Duration::from_millis(50).min(remaining));
                }
                Err(e) => panic!("客户端消息通道关闭：{e}；轨迹：{trails:?}"),
            }
        };
        assert_eq!(
            kind,
            FailKind::RePair,
            "撤销互信后应报「重新配对」而非 {kind:?}；消息：{message}"
        );
        assert!(
            message.contains("重新配对"),
            "文案应引导重新配对：{message}"
        );
        eprintln!("Runtime 撤销互信闭环：{kind:?} / {message}");
        client.stop();
        host2.stop();
    }

    /// 主机输入能力位接线（按键映射 P4 组合工具条预提示）：
    /// 与 hermitix-input 探测函数的位序对齐一致（WIN 位 -> ACK bit0）。
    /// 当前探测事实集为空，两端恒 0——本测试防「位映射面悄悄漂移」。
    #[test]
    fn host_input_caps_bits_mirror_probe_win_bit() {
        let unsupported = hermitix_input::probe_host_unsupported_mods();
        let expected_no_win = unsupported.contains(hermitix_core::Mods::WIN);
        assert_eq!(
            super::host_input_caps_bits() & ACK_INPUT_CAP_FLAG_NO_WIN != 0,
            expected_no_win,
            "探测事实变化时接线必须同步（本测试防止位映射面悄悄漂移）"
        );
    }
}
