// runtime 的 types 段（按规则 22 拆出；原模块级文档保持置顶）。

//! 串流运行时（M2-T01 单端口 + M1.1 加密 + PIN + 信任库 + 输入回传）：
//! 握手 / 视频 / 输入全部复用同一个 UDP 端口（对齐设计裁决的单端口语义；
//! 默认端口 48010，主机自定义端口下为设备宣告端口——host_listen_port 裁决），
//! 数据报由 `hermitix_transport::secure::stream_kind` 按 magic + stream 字节分流。
//! Host：绑定宣告端口 → 握手 → 加密捕获发送；同一 socket 上解密回传输入并注入系统。
//! Client：握手 → 校验信任库 → 解密显示；UI 事件经加密通道回传（与视频同一端口）。

pub(crate) use hermitix_audio::{
    frame_from_bytes, frame_to_bytes, AudioCapturer, AudioJitterBuffer, AudioPlayer,
    AUDIO_FRAME_SAMPLES,
};
#[cfg(windows)]
pub(crate) use hermitix_capture::dxgi::{
    desktop_texture_format, expected_desktop_format, DxgiCapturer,
};
#[cfg(windows)]
pub(crate) use hermitix_capture::gpu::GpuConverter;
pub(crate) use hermitix_capture::Capturer;
pub(crate) use hermitix_core::{
    append_frame_meta, consts, resolve_hdr_decision, strip_frame_meta, tag_payload, unpack_payload,
    CaptureBackend, ColorDepth, ColorSpace, Config, DeviceInfo, DisplayMode, DisplayReport,
    FrameMeta, HdrDecision, HdrMode, HermitixError, HostCommand, HostCommandOutcome,
    HostCommandReport, InputEvent, MediaKind, Result, ScreenMode, VideoDecoderChoice,
    VideoEncoderChoice,
};
pub(crate) use hermitix_input::Injector;
#[cfg(windows)]
pub(crate) use hermitix_media::mf::{H264Encoder, HevcMain10Encoder};
pub(crate) use hermitix_media::{select_decoder, select_encoder, VideoDecoder, VideoEncoder};
pub(crate) use hermitix_session::{
    DeviceIdentity, HandshakeInitiator, HandshakeResponder, HostSessionState, SessionContext,
    TrustCheck, TrustStore, ACK_INPUT_CAP_FLAG_NO_WIN, HELLO_CAP_FLAG_HEVC,
};
pub(crate) use hermitix_transport::secure::{
    stream_kind, CommandFlow, CommandPacket, DisplayFlow, DisplayPacket, SecureAudioReceiver,
    SecureAudioSender, SecureCommandReceiver, SecureCommandSender, SecureDisplayReceiver,
    SecureDisplaySender, SecureFrameReceiver, SecureFrameSender, SecureInputReceiver,
    SecureInputSender, SecureNackReceiver, SecureNackSender, StreamKind,
};
pub(crate) use std::collections::{BTreeMap, HashMap, HashSet};
pub(crate) use std::net::{IpAddr, Ipv4Addr, UdpSocket};
pub(crate) use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
pub(crate) use std::sync::{Arc, Mutex};
pub(crate) use std::time::{Duration, Instant};
#[cfg(windows)]
pub(crate) use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
#[cfg(windows)]
pub(crate) use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

/// 分发循环读超时（毫秒）：兼顾停止标志响应与延迟。
pub(crate) const DISPATCH_TIMEOUT_MS: u64 = 200;
/// 对端存活判定：超过该时长未收到当前对端的认证输入包（含 keepalive）视为断开。
pub(crate) const PEER_STALE_MS: u64 = 8000;
/// 握手成功后仍无首帧，不能无限黑屏等待。
pub(crate) const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(10);
/// 已有画面后长时间无新帧，判定视频流中断并允许重连。
pub(crate) const FRAME_GAP_TIMEOUT: Duration = Duration::from_secs(12);

/// 会话级 HDR 裁决输入（握手期确定，会话内不变）。
///
/// 收拢这些「同属握手事实」的参数，避免管线函数参数膨胀到 8 个
/// （clippy too_many_arguments 门槛 7）——参数打包本身也是可维护性负债。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct HdrGates {
    /// 对端是否上报 HEVC Main10 解码能力。
    pub peer_supports_hevc: bool,
    /// 是否协商到协议 v2（FrameMeta 尾随段载体）。
    pub protocol_v2: bool,
    /// 客户端请求的 HDR 模式；`None` = 线上请求位无法识别 → 保守不发 HDR。
    pub client_hdr_request: Option<HdrMode>,
}

impl HdrGates {
    /// 从会话上下文构造（主机侧）。
    pub fn from_ctx(ctx: &SessionContext) -> Self {
        Self {
            peer_supports_hevc: ctx.peer_supports_hevc(),
            protocol_v2: ctx.protocol_version >= consts::PROTOCOL_VERSION,
            client_hdr_request: ctx.peer_hdr_request(),
        }
    }
}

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
pub(crate) enum ThreadPriority {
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
pub(crate) fn raise_thread_priority(level: ThreadPriority) {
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
pub(crate) const GUIDE_FIRST_FRAME_GRACE: Duration = Duration::from_secs(120);
/// 主机侧采集宽限（与 GUIDE_FIRST_FRAME_GRACE 同源）：登录界面/会话 0/
/// 桌面被远控占用时截屏被拒属环境性失败——凭证登录与桌面交还的恢复窗口
/// 内保持会话不拆，桌面恢复后重建采集管线自然续推。有界，超限终断。
pub(crate) const CAPTURE_GRACE: Duration = GUIDE_FIRST_FRAME_GRACE;
/// 当前 Unix 毫秒（对端存活时钟用）。
pub(crate) fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
/// 音频帧节奏：10ms/帧（与传输格式一致）。
pub(crate) const AUDIO_TICK: Duration = Duration::from_millis(10);

/// 主机侧**已连接客户端**（R-14）。
///
/// 供 UI 设备页显示「谁正在看本机画面」，并把删除按钮升级为「撤销并断开」
/// （R-11 机制：删互信记录 + 登记撤销 → 在途会话立即断开、不自动重连）。
///
/// `name` 只用于展示（设备名可仿冒，**不参与任何安全判定**）；
/// 一切判定按 `fingerprint`（对端长期公钥指纹 = 信任库键）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostClientInfo {
    /// 对端长期公钥指纹（信任库键；撤销入口按它定位）。
    pub fingerprint: String,
    /// 客户端自报名称（仅展示）。
    pub name: String,
    /// 对端地址（仅展示）。
    pub addr: String,
}

/// 主机侧已连接客户端登记表（键 = 指纹）：共享句柄。
pub type HostClients = Arc<Mutex<BTreeMap<String, HostClientInfo>>>;

/// 只读观看者路数上限（协议 §12：最多 4 路，共享同一编码帧、不重复编码）。
///
/// 超过上限的新客户端在**握手阶段**即被拒（不进会话、不占编码资源）；
/// 控制器（带 INPUT 权限）不受此限——它不是「只读观看者」。
pub const MAX_VIEWERS: usize = 4;

/// 主机侧**接入门**（R-27 / 协议 §12）：只读观看者已满上限时拒绝该客户端。
///
/// 返回 Some((错误码, 原因)) = 拒绝；None = 放行。
/// 计数口径：当前**已连接**且**没有 INPUT 权限**的客户端数（共享同一编码帧的路数）。
pub fn viewer_cap_gate(clients: HostClients) -> hermitix_session::AdmissionGate {
    std::sync::Arc::new(move |pubkey: &[u8; 32]| {
        let store = TrustStore::load();
        let bits = store.permissions_for(pubkey);
        // **新客户端**（信任库里还没有它的记录 ✓）按默认全位处理 ✓（用户口径：
        // 正常授权即为可信 ✓）→ 它将成为控制器 ✓ → 不占只读路数 ✓。
        // 旧实现把「未知」一律当成只读观看者 ✓ → 4 路占满后**连控制器都接不进** ✓
        //（2026-12-10 端到端用例实测 ✓）——与协议 §12「控制器不受此限」冲突 ✓。
        if !store.has_record(pubkey) {
            return None;
        }
        if bits.allows_input() {
            // 控制器不受只读路数限制（它要的是控制权，不是多看一路）。
            return None;
        }
        let viewers = host_clients_snapshot(&clients)
            .iter()
            .filter(|c| {
                !TrustStore::load()
                    .permissions_for_fingerprint(&c.fingerprint)
                    .allows_input()
            })
            .count();
        if viewers >= MAX_VIEWERS {
            Some((
                hermitix_core::error_codes::generic(hermitix_core::error_codes::DOMAIN_SEC),
                format!("只读观看者已满 {MAX_VIEWERS} 路（共享同一编码帧）"),
            ))
        } else {
            None
        }
    })
}

/// 登记一个已连接客户端（主机侧握手成功后）。
pub fn host_clients_register(clients: &HostClients, info: HostClientInfo) {
    let mut map = clients.lock().unwrap_or_else(|e| e.into_inner());
    map.insert(info.fingerprint.clone(), info);
}

/// 注销一个已连接客户端（会话结束/断开）。返回是否确实登记过。
pub fn host_clients_unregister(clients: &HostClients, fingerprint: &str) -> bool {
    let mut map = clients.lock().unwrap_or_else(|e| e.into_inner());
    map.remove(fingerprint).is_some()
}

/// 已连接客户端快照（按名称 + 指纹稳定排序；UI 整表替换，不依赖顺序）。
pub fn host_clients_snapshot(clients: &HostClients) -> Vec<HostClientInfo> {
    let map = clients.lock().unwrap_or_else(|e| e.into_inner());
    let mut out: Vec<HostClientInfo> = map.values().cloned().collect();
    out.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| a.fingerprint.cmp(&b.fingerprint))
    });
    out
}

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
    /// M4-E 显示模式回执（Host 执行切换/会话建立时的拓扑快照）：
    /// 客户端据此更新观看页显示模式下拉与状态行（含拒绝/回退原因）。
    DisplayReport(DisplayReport),
    /// R6 P2（v0.11）复制模式镜像标记（Host FrameMeta.mirror → Client）：
    /// true = 主机「复制」显示模式，客户端把画面铺满观看窗（镜像显示器
    /// 语义）+ 输入坐标映射同步切铺满算法；仅在标记变化时发送（防每帧
    /// UI 刷屏）。
    MirrorView(bool),
    /// v0.13.0：安全桌面截图路径（进程内直抓的本机锁屏/登录画面，JPEG）。
    /// 客户端引导卡据此展示「主机当前画面」——替代已移除的凭证登录。
    SecureShot(String),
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
    /// 协议 §12：另一台设备请求接管控制权（主人 5 s 内确认才切换）。
    TakeoverRequest {
        /// 请求接管的客户端指纹。
        fingerprint: String,
    },
    /// 主机侧**已连接客户端**快照（R-14）：UI 设备页据此标注「正在看本机画面」
    /// 的行，并让删除按钮升级为「撤销并断开」。整表替换（幂等，不依赖顺序）。
    HostClients(Vec<HostClientInfo>),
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
    /// 配对码错误次数过多被限速锁定（F-DIS-004：5 次/60s）。
    /// 与 `PinMismatch` 区分——前者要等冷却结束，后者立刻可重试。
    RateLimited,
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
pub(crate) fn classify_failure(e: &HermitixError) -> (FailKind, String) {
    let (kind, msg) = match e {
        // 文案要点：主机配对码**会定时轮换**（默认 60 秒 ✓）→ 用户读码到提交
        // 之间可能已换新码 ✓；只说「不一致」会让用户误以为自己输错 ✓（2026-12-10
        // 用户报障：配对码正确却配对失败）。必须给出可执行的下一步 ✓。
        HermitixError::PinMismatch => (
            FailKind::PinMismatch,
            format!(
                "配对码未被主机接受——主机配对码会定时轮换（默认 {} 秒，可在主机设置里调整），你读到的码可能已过期；请让主机点「刷新配对码」后用新码重试",
                hermitix_core::config::PIN_REFRESH_DEFAULT_SECS
            ),
        ),
        // F-DIS-004：已限速锁定 → 如实告知剩余秒数（不是「再试一次」）。
        HermitixError::PinLocked { retry_after_secs } => (
            FailKind::RateLimited,
            format!(
                "配对码错误次数过多，已被限速锁定——{retry_after_secs} 秒后再试（期间重复提交无效）"
            ),
        ),
        // v0.4.3：互信被对端撤销 / 配对码已轮换——「重新配对」而非「核对当前码」。
        HermitixError::TrustRevoked(m) => (FailKind::RePair, m.clone()),
        // 超时的常见成因有两个 ✓（2026-12-10 实测：主机当前是**单会话串行** ✓——
        // 上一位客户端的会话还在推流时，新客户端的 HELLO 无人应答 ✓ → 等 ACK 超时 ✓）。
        // 文案必须把两个方向都点出来 ✓，否则用户只会反复点「连接」✓。
        HermitixError::Network(m) if is_timeout_message(m) => (
            FailKind::Timeout,
            format!(
                "连接超时：{m}。请确认主机已开启共享；主机若正为上一位客户端推流，需先断开那一位再连；首次使用请检查防火墙是否放行 Hermitix Twin"
            ),
        ),
        other => (FailKind::Other, format!("{other}")),
    };
    // R-25 / Q23：失败文案带上**稳定错误码 + 变体名**——用户只会看到这一行提示，
    // 没有码就无法把「这次失败」准确反馈给维护方（R-12 起码已是稳定契约）。
    (
        kind,
        format!("{msg}（0x{:04X} {}）", e.code(), e.variant_name()),
    )
}

/// 确定性错误：重试不会变好（配对码/指纹/协议参数），只报错不自动重连。
pub(crate) fn is_permanent_error(e: &HermitixError) -> bool {
    matches!(
        e,
        HermitixError::PinMismatch
            | HermitixError::PinLocked { .. }
            | HermitixError::TrustRevoked(_)
            | HermitixError::Protocol(_)
            | HermitixError::InvalidArgument(_)
            | HermitixError::Config(_)
    )
}

/// 观看中会话断线后的自动重连退避：1s 起翻倍，8s 封顶（attempt 从 1 开始）。
pub(crate) fn reconnect_backoff(attempt: u32) -> Duration {
    let shift = attempt.saturating_sub(1).min(3);
    Duration::from_secs(1 << shift)
}

/// accept/handshake 的暂态超时（含 Windows WSAETIMEDOUT / WSAEWOULDBLOCK）。
pub(crate) fn is_timeout_message(message: &str) -> bool {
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
pub(crate) fn is_conn_reset_message(message: &str) -> bool {
    let lower = message.to_lowercase();
    lower.contains("10054")
        || lower.contains("10053")
        || lower.contains("connection reset")
        || lower.contains("强迫关闭")
        || lower.contains("reset by peer")
}

/// 连接目标是否本机回环（客户端与主机同机的判据）：同机场景客户端若绑定
/// 主机同端口，HELLO 会环回给自己——见 `connect_once` 的端口选择注释。
pub(crate) fn is_loopback_host(host: &str) -> bool {
    host.starts_with("127.")
        || host == "::1"
        || host == "[::1]"
        || host.eq_ignore_ascii_case("localhost")
}

/// 主机侧信任门（v0.4.3）：accept 时按客户端长期公钥查信任库——仅 Mutual
/// 记录放行免 PIN 快速通道。签名随 [`HandshakeResponder::with_trust_gate`] 的
/// `fn(&[u8; 32]) -> bool`，每次 accept 现场查库（撤销即时生效）。
pub(crate) fn host_peer_is_mutual(pubkey: &[u8; 32]) -> bool {
    TrustStore::load().is_mutually_trusted(pubkey)
}

/// 主机侧**撤销门**（R-26 / 协议 §9）：被撤销的客户端在握手最前面即被拒绝。
///
/// 撤销是**黏性**的：重新配对不自动清除墓碑（设备可能已丢失、PIN 可能被旁人看到），
/// 只有主机主人显式「解除撤销」才恢复。
pub(crate) fn host_peer_is_revoked(pubkey: &[u8; 32]) -> bool {
    TrustStore::load().is_revoked(pubkey)
}

/// 主机侧互信落账（v0.4.3）：accept 成功后记录该客户端长期公钥为 Mutual。
/// 客户端名变化（改名）时同步覆盖；写盘失败由调用方提示但不拒会话。
pub(crate) fn host_mark_peer_mutual(pubkey: &[u8; 32], name: &str) -> Result<()> {
    TrustStore::load().mark_mutual(pubkey, name)
}

/// 配对码规范化：trim 后恰为 6 位 ASCII 数字才接受（纯函数，单测覆盖）。
/// 客户端入口校验与主机 set_host_pin 共用同一把尺，杜绝「显示与校验两套标准」。
pub fn normalize_pin6(pin: &str) -> Option<String> {
    let trimmed = pin.trim();
    (trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_digit())).then(|| trimmed.to_string())
}

/// 主机/客户端网络绑定端口。生产与发布构建恒为 `consts::DEFAULT_PORT`（48010，
/// 单端口约定不变）；仅 `cargo test` 且设置 `HT_TEST_PORT` 时改用自定义端口——
/// 本机 48010 被 Sunshine 等占用时，两条 Runtime 集成测试可在空闲端口真实跑通，
/// 不再「跳过即假绿」。测试侧用 PORT_HOOK_LOCK 串行，避免进程级环境变量竞争。
#[cfg(test)]
pub(crate) fn bind_port() -> u16 {
    std::env::var("HT_TEST_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(consts::DEFAULT_PORT)
}

/// 非测试构建：端口永远等于协议约定的 DEFAULT_PORT（内联为零开销常量）。
#[cfg(not(test))]
#[inline]
pub(crate) fn bind_port() -> u16 {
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

/// 客户端目标地址解析（R-8）：**优先用发现缓存里的最新地址**。
///
/// 背景（设计 `方案文档-互信配对与端口加密变化兼容-2026-12-06.md` 场景 1/2/7）：
/// 主机换了 IP 或端口后，客户端应当能**自动找回**。原先重连只重试会话开始时
/// 缓存下来的地址（`hs_target` 一次构建、终身不变）——主机换 IP 后自动重连
/// 永远连不上旧地址，只能靠用户手动在设备列表重选，**场景不成立**。
///
/// 语义：
/// - `discovered` 有该主机名的新地址 → 用新地址（IP/端口变化后自动找回）；
/// - 没有（主机下线、或发现列表里暂时没有它）→ **沿用当前地址**
///   （不得因缺数据而乱连、也不得放弃重试）；
/// - 地址为空串 → 视为无发现结果（不得连到空地址）。
///
/// 主机身份以**名字**为键：与本应用既有的信任身份口径一致（`has_mutual_named`
/// 按名字判互信）。同名不同机的风险由握手期指纹校验兜底（认错设备会被互信/配对
/// 校验挡住，不会静默连上）。
pub(crate) fn resolve_client_target(
    host_name: &str,
    fallback: &str,
    discovered: &HashMap<String, (String, u16)>,
) -> String {
    match discovered.get(host_name) {
        Some((addr, port)) if !addr.is_empty() => format!("{}:{}", addr, session_peer_port(*port)),
        _ => fallback.to_string(),
    }
}

/// R-11：会话期**撤销监视器**（会话循环按 tick 查一次）。
///
/// 语义：会话开始时对端是互信设备；用户在设备页删掉它的互信记录 → 指纹进入撤销集合
/// → 本监视器报告「已撤销」→ 会话循环**立即**结束会话，且上层按永久错误处理
/// （**不自动重连/重配**——撤销若被自动重连抵消，等于没撤销）。
pub(crate) struct RevocationWatch {
    revoked: Arc<Mutex<HashSet<String>>>,
    fingerprint: String,
}

impl RevocationWatch {
    /// 用对端公钥构造监视器（指纹口径与信任库一致）。
    pub(crate) fn new(revoked: Arc<Mutex<HashSet<String>>>, peer_pubkey: &[u8; 32]) -> Self {
        Self {
            revoked,
            fingerprint: hermitix_session::TrustStore::fingerprint(peer_pubkey),
        }
    }

    /// 对端是否已被撤销。
    pub(crate) fn is_revoked(&self) -> bool {
        let set = self.revoked.lock().unwrap_or_else(|e| e.into_inner());
        set.contains(&self.fingerprint)
    }
}

/// 客户端目标解析入口（按主机名查发现缓存）。
///
/// 客户端线程只持有缓存句柄（`Arc`），不持有 `&Runtime`——故做成自由函数，
/// 避免「方法在 Runtime 上、调用方却拿不到 Runtime」的接线别扭。
pub(crate) fn client_target_from_cache(
    cache: &Arc<Mutex<HashMap<String, (String, u16)>>>,
    host_name: &str,
    fallback: &str,
) -> String {
    let map = cache.lock().unwrap_or_else(|e| e.into_inner());
    resolve_client_target(host_name, fallback, &map)
}

impl Runtime {
    /// R-11：撤销对端互信（按指纹）——在途会话立即断开，且不自动重连/重配。
    ///
    /// 由「设备页删除互信记录」调用（见 `crate::trust_actions::delete_trust_entry`）。
    pub fn revoke_peer(&self, fingerprint: &str) {
        let mut set = self.revoked_peers.lock().unwrap_or_else(|e| e.into_inner());
        set.insert(fingerprint.to_string());
    }

    /// 发布最新的发现列表（UI 每次 mDNS 轮询后调用）。
    ///
    /// 客户端重连据此解析目标地址——主机换 IP/端口后自动找回（设计场景 1/2/7）。
    /// 整表替换：主机下线时其条目自然消失，重连回落到旧地址继续退避重试。
    pub fn publish_discovered_hosts(&self, devices: &[DeviceInfo]) {
        let mut map = self
            .discovered_hosts
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        map.clear();
        for d in devices {
            if d.name.is_empty() || d.addr.is_empty() {
                continue;
            }
            map.insert(d.name.clone(), (d.addr.clone(), d.port));
        }
    }
}

/// 客户端视频看门狗：区分“从未出首帧”和“播放中断”，避免观看页无限等待。
/// `first_frame_grace` 为首帧宽限（常规 10s；主机桌面不可见的登录窗口放宽，
/// 见 GUIDE_FIRST_FRAME_GRACE）——两者都有界，超限同样拆会话。
pub(crate) fn video_stall_reason(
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
    /// 主机侧 HDR 策略（`host_display.profile.hdr`，R5）：Auto 跟随源 / Sdr 强制 SDR /
    /// Hdr 强制 HDR（源不支持则回落并告知）。
    ///
    /// 这是**主机自己**的策略；客户端的请求另由握手携带，二者在
    /// `resolve_hdr_decision` 里求交。
    pub hdr_mode: HdrMode,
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
            hdr_mode: HdrMode::Auto,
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
            hdr_mode: cfg.host_display.profile.hdr,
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

/// M4-E：客户端发送显示模式请求的共享句柄（Client → Host，input_key 域）。
/// 与 InputHandle 同生命周期：握手成功后写入，会话结束/断开后清空。
pub type DisplayHandle = Arc<Mutex<Option<SecureDisplaySender>>>;

/// R3：客户端发送主机指令的共享句柄（Client → Host，input_key 域）。
/// 与 DisplayHandle 同生命周期：握手成功后写入，会话结束/断开后清空。
pub type CommandHandle = Arc<Mutex<Option<SecureCommandSender>>>;

/// 运行时句柄，Drop 时通知所有线程停止。
pub struct Runtime {
    pub(crate) stop: Arc<AtomicBool>,
    pub(crate) handles: Vec<std::thread::JoinHandle<()>>,
    /// Client 握手成功后填入，UI 通过 send_input 发送事件。
    pub(crate) input_handle: InputHandle,
    /// M4-E：Client 握手成功后填入，UI 通过 send_display_mode 切换对方显示模式。
    pub(crate) display_handle: DisplayHandle,
    /// R3：Client 握手成功后填入，UI 通过 send_host_command 发送主机指令。
    pub(crate) command_handle: CommandHandle,
    /// 播放音量（f32 位模式存 AtomicU32，UI 滑块实时更新）。
    pub(crate) audio_volume: Arc<AtomicU32>,
    /// 音频开关（会话中热切换：采集/播放线程按需出声，线程常驻）。
    pub(crate) audio_on: Arc<AtomicBool>,
    /// 客户端输入/心跳目标（握手成功后由线程写入；keepalive 线程读取）。
    pub(crate) input_target: Arc<Mutex<String>>,
    /// 主机视频设置快照；修改后采集循环在当前会话内安全重建。
    pub(crate) video_settings: Arc<Mutex<VideoSettings>>,
    /// 客户端音频起播预填充帧数（10ms/帧），活动会话播放线程每次 tick 读取。
    pub(crate) audio_jitter_frames: Arc<AtomicU32>,
    /// 主机当前生效配对码（v0.4.0「刷新配对码」）：accept 循环每次握手前读取，
    /// UI 刷新/自动轮换写这里——下一个客户端即时用上新码，在途会话不受影响。
    /// 值恒为 6 位数字（normalize_pin6 校验后写入）。
    pub(crate) host_pin: Arc<Mutex<String>>,
    /// 主机**实际**监听端口（v0.14.0 R4）：自动模式下可能与宣告端口不同
    /// （端口被占用时 `portpick::bind_udp_port` 会退避）。UI 读它调用
    /// `Advertiser::update_port` 重新广播，否则客户端仍按旧端口连接——
    /// 已互信设备就会退化成需要重新配对（R6 失效）。0 = 尚未绑定。
    pub(crate) host_listen_actual: Arc<AtomicU32>,
    /// 端口策略（v0.14.0 R4）：设置页写入，`start_host` 读取。
    /// 默认 Auto（自动选择空闲端口）。设为 Fixed 时严格使用宣告端口，
    /// 被占用则明确报错，绝不静默换端口。
    pub(crate) host_port_mode: hermitix_core::PortMode,
    /// R-11：**撤销的对端指纹集合**（设计 §9 撤销语义）。
    ///
    /// 用户在设备页删除某台设备的互信记录时登记其指纹：
    /// - 在途会话**立即**断开（不等自然超时/看门狗）；
    /// - **不自动重连/重配**（撤销 ≠ 一会儿又自动信任回来）；
    /// - 用户显式重新连接并配对成功后才解除（`clear_revoked_peer`）。
    pub(crate) revoked_peers: Arc<Mutex<HashSet<String>>>,
    /// R-8：**发现地址缓存**（主机名 → (地址, 端口）。
    ///
    /// UI 每次 mDNS 轮询后把最新设备列表发布进来；客户端重连时据此解析
    /// 目标地址——主机换 IP/端口后能自动找回（设计场景 1/2/7），
    /// 而不是永远重试会话开始时的旧地址。
    pub(crate) discovered_hosts: Arc<Mutex<HashMap<String, (String, u16)>>>,
    /// R-14：主机侧**已连接客户端**（指纹 → 信息）。
    ///
    /// UI 设备页据此显示「谁正在看本机画面」，并对已连接设备提供一键撤销
    /// （删互信记录 + 登记撤销 → 在途会话立即断开、不自动重连，R-11 机制）。
    /// S5.2b：主机级产帧池 ✓（按客户端能力分桶 ✓ → 同桶共享同一份编码 ✓）。
    pub(crate) producer_pool: Arc<crate::runtime::producer_pool::ProducerPool>,
    /// **会话线程**句柄表 ✓（主机线程内部派生 ✓ → 与 Runtime 共享 ✓）→ stop() 统一回收 ✓。
    ///
    /// 为什么需要 ✓：会话线程在**主机 accept 线程内部**派生 ✓ → 它拿不到 `&mut self` ✓
    /// → 句柄若就地丢弃 ✓，`Runtime::stop()` 就**等不到它退出** ✓（线程游离 ✓）。
    pub(crate) session_handles: Arc<Mutex<Vec<std::thread::JoinHandle<()>>>>,
    pub(crate) host_clients: HostClients,
}

/// 端口模式裁定（v0.14.0 R4）：配置档优先，但**自定义端口恒按 Fixed**。
///
/// 为什么不能让自定义端口也退避：v0.9.7 修的正是「宣告 X 却听 48010，
/// 对端全部连不上」。用户显式填了端口就是 Fixed 意图，自动退避会让
/// 已配对客户端按宣告端口连到无人监听处。
///
/// 提取成自由纯函数是为了可单测——绑定路径依赖真实网络，跑不起；
/// 但裁定逻辑必须锁死，否则「端口模式」配置就是装饰品。
pub(crate) fn effective_port_mode(
    configured: hermitix_core::PortMode,
    device_port: u16,
) -> hermitix_core::PortMode {
    match configured {
        hermitix_core::PortMode::Fixed => hermitix_core::PortMode::Fixed,
        hermitix_core::PortMode::Auto => {
            if device_port == 0 || device_port == consts::DEFAULT_PORT {
                hermitix_core::PortMode::Auto
            } else {
                hermitix_core::PortMode::Fixed
            }
        }
    }
}
