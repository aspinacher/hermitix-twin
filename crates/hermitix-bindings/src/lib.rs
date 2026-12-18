//! Hermitix Twin 跨语言 FFI 门面（M3-T01）。
//!
//! UniFFI（UDL 声明 + scaffolding）导出设备发现与会话创建的最小稳定面，
//! 供 Android(Kotlin)/iOS(Swift)/鸿蒙(ArkTS, 经 NAPI 调 UNIFFI C ABI) 原生壳调用。
//!
//! 语言绑定由 `scripts/gen-bindings.sh`（`cargo run -p hermitix-bindgen`）生成到
//! `bindings/<lang>/`；本机（Windows x64）产物为 `libhermitix_bindings.dll` / `.lib`。
//!
//! 设计约束（对齐《平台适配/移动系统》《平台适配/大屏与鸿蒙》）：
//! - iOS/鸿蒙仅 Client：本门面只暴露 Client 侧能力（发现、连接），不含 Host 起流；
//! - 错误跨 FFI 统一 u16 code + message，家族对齐《系统架构/模块与接口》ErrorCode；
//! - 句柄均为 FFI 安全对象（Arc 语义由 UniFFI scaffolding 托管）。

uniffi::include_scaffolding!("hermitix");

// M3-T05 P1b：媒体/输入接线实体（适配器 + InputDto 类型 + 映射）；lib.rs 保持薄壳。
// DTO 类型必须在此作用域可见：scaffolding 生成的 FfiConverter 按名字绑定它们。
mod media;
pub use media::{InputDto, InputKind, InputPhaseDto, InputTouchPhaseDto, MediaSink};

use hermitix_client::MediaSession;
use hermitix_core::error_codes;
use hermitix_core::HermitixError;
use hermitix_discovery::Discoverer;
use hermitix_session::{DeviceIdentity, HandshakeInitiator, SessionContext};
use std::net::UdpSocket;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// mDNS 轮询窗口的下限/上限（毫秒）：下限保证有应答时间，上限防原生壳误传超大值。
const LIST_HOSTS_MIN_MS: u64 = 250;
const LIST_HOSTS_MAX_MS: u64 = 10_000;
/// 轮询间隔：mDNS 应答到达后即可在下一轮 poll 出现。
const LIST_HOSTS_POLL_MS: u64 = 250;

//
// - 具体条件复用权威登记码（高 4 位为域：DIS/SES/HST/CLI/INP/AUD/VID/NET/SEC/SYS/UI）；
// - 泛化子系统错误用该域的泛化槽 `0xX00F`；
// - 变体名 ↔ 码的映射表见 `error_codes::ERROR_CODES`，机检拿它与三处权威文档比对。
//
// 此处**不再自带任何私有 const**：重构前这里另写了一套（0x2003=PinMismatch、
// 0x0002=InvalidArgument、0x5001=Discovery…），与文档撞号且域归属错位——

/// 跨 FFI 错误对象（UDL `[Error] interface`：成员方法=变体，参数=变体字段）。
///
/// 每个变体携带稳定 `code`（u16，家族码段）与可读 `message`；原生壳按变体类型
/// 分流（Swift/Kotlin `switch`/`when` 直分），`code` 供日志与跨版本对齐。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HermitixFfiError {
    /// 无效参数（SYS 域泛化槽 0xA00F）。
    InvalidArgument { code: u16, message: String },
    /// 协议错误（SES 域泛化槽 0x200F）。
    Protocol { code: u16, message: String },
    /// 捕获错误（HST 域泛化槽 0x300F）。
    Capture { code: u16, message: String },
    /// 编码错误（HST 域泛化槽 0x300F；与捕获同槽，靠**变体名**区分）。
    Encode { code: u16, message: String },
    /// 解码错误（CLI 域泛化槽 0x400F）。
    Decode { code: u16, message: String },
    /// 媒体子系统错误（VID 域泛化槽 0x700F；跨音视频的**已知近似**，拆分该变体另立项）。
    Media { code: u16, message: String },
    /// 配置错误（SYS 域，复用 `CONFIG_INVALID` 0xA001）。
    Config { code: u16, message: String },
    /// 设备发现错误（DIS 域泛化槽 0x100F）。
    Discovery { code: u16, message: String },
    /// 输入注入错误（INP 域泛化槽 0x500F）。
    Input { code: u16, message: String },
    /// 网络错误（NET 域泛化槽 0x800F）。
    Network { code: u16, message: String },
    /// 配对码不一致（DIS 域，`PIN_MISMATCH` 0x1003）：码错，可立即重试。
    PinMismatch { code: u16, message: String },
    /// 配对码错误次数过多已锁定（DIS 域，`PIN_LOCKED` 0x1004）：须等待剩余秒数。
    PinLocked { code: u16, message: String },
    /// 互信已撤销 / 配对码已轮换（SEC 域，`DEVICE_REVOKED` 0x9002）：须重新配对。
    TrustRevoked { code: u16, message: String },
}

impl HermitixFfiError {
    /// 稳定错误码（u16）。
    pub fn code(&self) -> u16 {
        match self {
            Self::InvalidArgument { code, .. }
            | Self::Protocol { code, .. }
            | Self::Capture { code, .. }
            | Self::Encode { code, .. }
            | Self::Decode { code, .. }
            | Self::Media { code, .. }
            | Self::Config { code, .. }
            | Self::Discovery { code, .. }
            | Self::Input { code, .. }
            | Self::Network { code, .. }
            | Self::PinMismatch { code, .. }
            | Self::PinLocked { code, .. }
            | Self::TrustRevoked { code, .. } => *code,
        }
    }

    /// 可读信息（含底层错误链）。
    pub fn message(&self) -> String {
        match self {
            Self::InvalidArgument { message, .. }
            | Self::Protocol { message, .. }
            | Self::Capture { message, .. }
            | Self::Encode { message, .. }
            | Self::Decode { message, .. }
            | Self::Media { message, .. }
            | Self::Config { message, .. }
            | Self::Discovery { message, .. }
            | Self::Input { message, .. }
            | Self::Network { message, .. }
            | Self::PinMismatch { message, .. }
            | Self::PinLocked { message, .. }
            | Self::TrustRevoked { message, .. } => message.clone(),
        }
    }

    /// 设备发现错误（DIS 域泛化槽）。
    fn discovery(message: impl Into<String>) -> Self {
        Self::Discovery {
            code: error_codes::generic(error_codes::DOMAIN_DIS),
            message: message.into(),
        }
    }

    /// 网络错误（NET 域泛化槽）。
    fn network(message: impl Into<String>) -> Self {
        Self::Network {
            code: error_codes::generic(error_codes::DOMAIN_NET),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for HermitixFfiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "0x{:04X}: {}", self.code(), self.message())
    }
}

impl std::error::Error for HermitixFfiError {}

impl From<HermitixError> for HermitixFfiError {
    fn from(e: HermitixError) -> Self {
        // 码只从 core 的登记表取（`hermitix_core::error_codes` 是唯一真相源），
        let code = e.code();
        match e {
            HermitixError::Capture(m) => Self::Capture {
                code,
                message: format!("捕获错误: {m}"),
            },
            HermitixError::Encode(m) => Self::Encode {
                code,
                message: format!("编码错误: {m}"),
            },
            HermitixError::Decode(m) => Self::Decode {
                code,
                message: format!("解码错误: {m}"),
            },
            HermitixError::Media(m) => Self::Media {
                code,
                message: format!("媒体子系统错误: {m}"),
            },
            HermitixError::Network(m) => Self::Network {
                code,
                message: format!("网络错误: {m}"),
            },
            HermitixError::Input(m) => Self::Input {
                code,
                message: format!("输入注入错误: {m}"),
            },
            HermitixError::Discovery(m) => Self::Discovery {
                code,
                message: format!("设备发现错误: {m}"),
            },
            HermitixError::Config(m) => Self::Config {
                code,
                message: format!("配置错误: {m}"),
            },
            HermitixError::Protocol(m) => Self::Protocol {
                code,
                message: format!("协议错误: {m}"),
            },
            HermitixError::InvalidArgument(m) => Self::InvalidArgument {
                code,
                message: format!("无效参数: {m}"),
            },
            // 码错（DIS 0x1003）：独立变体 + 独立码——壳层据此提示「核对配对码」并允许重试。
            HermitixError::PinMismatch => Self::PinMismatch {
                code,
                message: "配对码不一致，握手被拒绝".into(),
            },
            // F-DIS-004：限速锁定独立错误码（DIS 0x1004）——壳层要能区分「码错可立即重试」
            // 与「已锁定需等待」，否则只能一律提示重试，反而加速爆破。
            HermitixError::PinLocked { retry_after_secs } => Self::PinLocked {
                code,
                message: format!("配对码错误次数过多，已锁定（{retry_after_secs} 秒后可再试）"),
            },
            // 壳层据此提示「重新配对」，不再与「其他协议错」混作一谈。
            HermitixError::TrustRevoked(m) => Self::TrustRevoked {
                code,
                message: format!("互信失效: {m}"),
            },
        }
    }
}

impl From<HermitixFfiError> for HermitixError {
    /// 反向映射保留**变体语义**（不还原具体 message），供 Rust 侧测试与未来回调用。
    ///
    /// `PinLocked` 的剩余秒数只存在于 message 文案里：反向映射**不解析文案**，
    /// 填 0 表示「未知」——需要秒数的调用方应直接读 FFI 侧的 message。
    fn from(e: HermitixFfiError) -> Self {
        match e {
            HermitixFfiError::Capture { message, .. } => HermitixError::Capture(message),
            HermitixFfiError::Encode { message, .. } => HermitixError::Encode(message),
            HermitixFfiError::Decode { message, .. } => HermitixError::Decode(message),
            HermitixFfiError::Media { message, .. } => HermitixError::Media(message),
            HermitixFfiError::Network { message, .. } => HermitixError::Network(message),
            HermitixFfiError::Input { message, .. } => HermitixError::Input(message),
            HermitixFfiError::Discovery { message, .. } => HermitixError::Discovery(message),
            HermitixFfiError::Config { message, .. } => HermitixError::Config(message),
            HermitixFfiError::Protocol { message, .. } => HermitixError::Protocol(message),
            HermitixFfiError::InvalidArgument { message, .. } => {
                HermitixError::InvalidArgument(message)
            }
            HermitixFfiError::PinMismatch { .. } => HermitixError::PinMismatch,
            HermitixFfiError::PinLocked { .. } => HermitixError::PinLocked {
                retry_after_secs: 0,
            },
            HermitixFfiError::TrustRevoked { message, .. } => HermitixError::TrustRevoked(message),
        }
    }
}

impl From<std::io::Error> for HermitixFfiError {
    /// socket 绑定/收发等 IO 错误归入网络域。
    fn from(e: std::io::Error) -> Self {
        Self::network(format!("IO 错误: {e}"))
    }
}

/// 设备列表条目（UDL `dictionary`，Plain Old Data）。
pub struct DeviceEntry {
    pub id: String,
    pub name: String,
    pub addr: String,
    pub paired: bool,
}

impl From<hermitix_core::DeviceInfo> for DeviceEntry {
    fn from(d: hermitix_core::DeviceInfo) -> Self {
        Self {
            id: d.id,
            name: d.name,
            addr: format!("{}:{}", d.addr, d.port),
            // 配对状态查询属 TrustStore 接线后的增量（M3-T01 先恒 false）。
            paired: false,
        }
    }
}

/// 主机侧应用目录条目（UDL `dictionary`，AppTile 数据链路②b；core AppEntry 1:1）。
pub struct AppEntry {
    pub id: String,
    pub name: String,
    pub exe_path: String,
    pub window_title_hint: Option<String>,
    pub artwork_path: Option<String>,
}

impl From<hermitix_core::AppEntry> for AppEntry {
    fn from(e: hermitix_core::AppEntry) -> Self {
        Self {
            id: e.id,
            name: e.name,
            exe_path: e.exe_path,
            window_title_hint: e.window_title_hint,
            artwork_path: e.artwork_path,
        }
    }
}

/// 会话句柄（UDL `interface`，object 语义）。
pub struct Session {
    ctx: SessionContext,
    peer: String,
    /// 媒体管线（M3-T05 P1b）：connect 时随握手产物构造（不 spawn 线程，握手 socket
    /// Arc 共享）；start_media spawn 分发/音频/keepalive 三线程，stop_media join 复位后
    /// 可再 start。epoch() 读其活纪元（R4：§10 轮换后漂移，非握手快照）。
    media: MediaSession,
}

impl Session {
    /// 会话 ID（4 字节 hex）。
    pub fn session_id_hex(&self) -> String {
        hex(&self.ctx.session_id)
    }

    /// 对端地址 "ip:port"。
    pub fn peer_addr(&self) -> String {
        self.peer.clone()
    }

    /// 当前纪元（**活值**，R4）：媒体启动前 = 握手纪元；start_media 后随接收器活纪元
    /// （§10 轮换由分发线程更新，hermitix-client epoch_live）。
    pub fn epoch(&self) -> u64 {
        self.media.epoch()
    }

    /// 启动媒体接收与输入通道：壳回调对象经 SinkForwarder 适配后交给管线三线程
    /// （Arc 生命周期见 media 模块头——join 完成前回调对象不悬空）。
    /// 重复 start = InvalidArgument（MediaSession::start 契约）；stop_media 后可再 start。
    pub fn start_media(
        &self,
        sink: Box<dyn MediaSink>,
        audio: bool,
    ) -> Result<(), HermitixFfiError> {
        let forwarder = Arc::new(media::SinkForwarder::new(sink));
        self.media.start(forwarder, audio)?;
        Ok(())
    }

    /// 音频热开关（Runtime::set_audio_enabled 语义）：直转 MediaSession 原子门控，
    /// 关闭期间分发不填缓冲、音频线程不投递。
    pub fn set_audio_enabled(&self, on: bool) -> Result<(), HermitixFfiError> {
        self.media.set_audio_enabled(on);
        Ok(())
    }

    /// 停止媒体（幂等）：停分发/音频/keepalive 三线程并 join；之后可再 start_media。
    pub fn stop_media(&self) -> Result<(), HermitixFfiError> {
        self.media.stop()?;
        Ok(())
    }

    /// 发送输入事件：InputDto→InputEvent 逐变体映射（失败 = InvalidArgument，media 模块），
    /// 再经 MediaSession::send_input 发送回线 seq。v2 门（Chord/Touch 需协议 v2）由
    /// transport secure.rs:548-555 判定，旧对端回 Protocol 码——本层不重复判定。
    pub fn send_input(&self, event: InputDto) -> Result<u64, HermitixFfiError> {
        let ev = media::input_dto_to_event(&event)?;
        self.media.send_input(ev).map_err(HermitixFfiError::from)
    }

    /// 主机侧应用目录查询（AppTile 数据链路②b）：透传 MediaSession::list_apps
    /// （ListApps → 既有指令回执通道 → payload JSON → core AppEntry），再 1:1
    /// 映射为 UDL dictionary。错误口径（core 层判定）：超时 = Network 域；
    /// 旧版本对端/回执照旧/载荷非法 = Protocol 域；管线未启动 = InvalidArgument。
    pub fn list_apps(&self) -> Result<Vec<AppEntry>, HermitixFfiError> {
        self.media
            .list_apps()
            .map(|entries| entries.into_iter().map(AppEntry::from).collect())
            .map_err(HermitixFfiError::from)
    }

    /// 应用窗口采集目标切换（AppTile 数据链路②c）：透传 MediaSession::start_app
    /// （CaptureTarget → 主机窗口匹配 → PrintWindow；"desktop" = 回桌面采集）。
    /// 错误口径（core 层判定，与 list_apps 同族）：超时 = Network 域；旧版本对端/
    /// 回执照旧（应用未运行/无可见窗口/目录无此条目）= Protocol 域；管线未启动
    /// = InvalidArgument。
    pub fn start_app(&self, app_id: String) -> Result<(), HermitixFfiError> {
        self.media
            .start_app(&app_id)
            .map_err(HermitixFfiError::from)
    }
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("peer", &self.peer)
            .field("epoch", &self.ctx.epoch)
            .finish()
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 轮询局域网 Host（Client 设备列表）。
pub fn list_hosts(timeout_ms: u64) -> Result<Vec<DeviceEntry>, HermitixFfiError> {
    let timeout = Duration::from_millis(timeout_ms.clamp(LIST_HOSTS_MIN_MS, LIST_HOSTS_MAX_MS));
    // 发现类失败必须归 **DIS 域**（0x1xxx），不能顺着 `?` 落到泛化 IO 错误（NET 域）——
    // 否则壳层分不清「mDNS 守护没起来」与「网络不通」。
    let mut discoverer = Discoverer::start()
        .map_err(|e| HermitixFfiError::discovery(format!("发现服务启动失败: {e}")))?;
    let deadline = Instant::now() + timeout;
    let mut entries: Vec<DeviceEntry> = Vec::new();
    loop {
        let polled = discoverer
            .poll()
            .map_err(|e| HermitixFfiError::discovery(format!("mDNS 轮询失败: {e}")))?;
        for d in polled {
            entries.push(DeviceEntry::from(d));
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(LIST_HOSTS_POLL_MS));
    }
    // 同一设备可能多次解析（地址刷新）：按 id 保留最后一条，名称排序稳定输出。
    let mut by_id = std::collections::HashMap::new();
    for e in entries {
        by_id.insert(e.id.clone(), e);
    }
    let mut out: Vec<DeviceEntry> = by_id.into_values().collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// 与指定 Host 建立会话（Client 侧握手）。
/// 返回 `Arc<Session>`：UDL interface 句柄由 UniFFI scaffolding 托管引用计数。
///
/// `identity_dir`（阶段 1b，Moonlight 式配对）：持久设备身份目录——非空时从该目录
/// 加载/创建身份；空串 = 回落 app_data_dir 默认位（桌面便携红线不变）。持久身份使
/// 对端公钥指纹跨连接稳定 → 主机信任库单一记录（旧 `with_pin` ephemeral 身份每连接
/// 换新公钥 → 信任库堆积同名重复记录，即用户实测的 23 条问题）。
pub fn connect(
    addr: String,
    pin: String,
    identity_dir: String,
) -> Result<Arc<Session>, HermitixFfiError> {
    let socket = Arc::new(UdpSocket::bind("0.0.0.0:0")?);
    let identity = if identity_dir.is_empty() {
        DeviceIdentity::load_or_create()?
    } else {
        DeviceIdentity::load_or_create_at(std::path::Path::new(&identity_dir))?
    };
    // trust_fast：恒申请快速通道；主机不认指纹自动回落 PIN+VERIFY（阶段 1a 已证，
    // 旧主机/陌生设备透明降级；twin client_start.rs:102-104 同构先例）。
    let initiator = HandshakeInitiator::with_identity(identity, pin.trim())?.with_trust_fast(true);
    let ctx = initiator.handshake(&socket, &addr, "绑定客户端")?;
    // 媒体管线随握手构造（不 spawn 线程；start_media 才起三线程）。
    // host_guidance=false：v1 壳不传该语义，首帧宽限 10s（twin 同源默认）。
    let media = MediaSession::new(ctx.clone(), socket, addr.clone(), false);
    Ok(Arc::new(Session {
        ctx,
        peer: addr,
        media,
    }))
}

/// Rust core 版本。
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hermitix_session::{HandshakeResponder, TrustStore};
    use std::thread;

    /// 起一个回环 Host，返回其地址；线程随测试进程结束（守护线程）。
    /// socket 在返回前绑定、端口由 OS 指派（:0 + local_addr 回读）：
    /// ① 绑定先于线程调度——客户端 HELLO 到达时 OS 已把数据报排进 socket 缓冲，
    ///    测试线程与 Host 线程零时序依赖。反例（本箱曾踩的并行竞态）：绑定放在线程
    ///    内 + 固定端口 + 调用方睡 50ms——CPU 争抢下线程调度一旦超过 50ms，HELLO
    ///    打在未绑定端口上，Windows 回 ICMP port-unreachable，客户端 recv 得
    ///    10054（ConnectionReset），handshake 按致命网络错误立即返回 → 用例偶发
    ///    FAILED（隔离单跑恒绿、全量并行跑偶发）。② 临时端口消除多个测试二进制
    ///    并行时的固定端口互撞。与 hermitix-session 测试「先绑定后 spawn」纪律一致。
    fn spawn_host(pin: &str) -> String {
        let responder = HandshakeResponder::with_pin(pin).unwrap();
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = socket.local_addr().unwrap().to_string();
        thread::spawn(move || {
            let _ = responder.accept(&socket);
        });
        addr
    }

    #[test]
    fn error_code_mapping_is_stable() {
        assert_eq!(
            HermitixFfiError::from(HermitixError::Capture("x".into())).code(),
            0x300F
        );
        assert_eq!(
            HermitixFfiError::from(HermitixError::Network("x".into())).code(),
            0x800F
        );
        assert_eq!(
            HermitixFfiError::from(HermitixError::InvalidArgument("x".into())).code(),
            0xA00F
        );
        let e = HermitixFfiError::from(HermitixError::Discovery("mDNS 挂了".into()));
        assert_eq!(e.code(), 0x100F);
        assert!(e.message().contains("mDNS"));
        // 反向映射保留域语义。
        assert!(matches!(
            HermitixError::from(e),
            HermitixError::Discovery(_)
        ));
    }

    /// 门面层若私自写死数字，这条会红。
    #[test]
    fn ffi_codes_come_from_the_core_registry() {
        let samples = [
            HermitixError::Capture("x".into()),
            HermitixError::Encode("x".into()),
            HermitixError::Decode("x".into()),
            HermitixError::Media("x".into()),
            HermitixError::Network("x".into()),
            HermitixError::Input("x".into()),
            HermitixError::Discovery("x".into()),
            HermitixError::Config("x".into()),
            HermitixError::Protocol("x".into()),
            HermitixError::InvalidArgument("x".into()),
            HermitixError::PinMismatch,
            HermitixError::PinLocked {
                retry_after_secs: 30,
            },
            HermitixError::TrustRevoked("x".into()),
        ];
        for err in samples {
            let name = err.variant_name();
            let entry = error_codes::entry_of(name)
                .unwrap_or_else(|| panic!("变体 {name} 未在 core 登记表里"));
            let ffi = HermitixFfiError::from(err);
            assert_eq!(
                ffi.code(),
                entry.code,
                "{name} 的 FFI 码与 core 登记码不一致"
            );
        }
    }

    #[test]
    fn pin_and_revocation_errors_are_distinguishable() {
        let mismatch = HermitixFfiError::from(HermitixError::PinMismatch);
        let locked = HermitixFfiError::from(HermitixError::PinLocked {
            retry_after_secs: 42,
        });
        let revoked = HermitixFfiError::from(HermitixError::TrustRevoked("互信已撤销".into()));
        let generic = HermitixFfiError::from(HermitixError::Protocol("协议错误".into()));
        assert_eq!(mismatch.code(), 0x1003);
        assert_eq!(locked.code(), 0x1004);
        assert_eq!(revoked.code(), 0x9002);
        assert_eq!(generic.code(), 0x200F);
        assert_ne!(mismatch.code(), locked.code());
        assert_ne!(revoked.code(), generic.code());
        // 变体名也要分得开（壳层按变体分流，不只看码）。
        assert!(matches!(mismatch, HermitixFfiError::PinMismatch { .. }));
        assert!(matches!(locked, HermitixFfiError::PinLocked { .. }));
        assert!(matches!(revoked, HermitixFfiError::TrustRevoked { .. }));
        assert!(locked.message().contains("42"));
    }

    #[test]
    fn connect_roundtrip_on_loopback() {
        let addr = spawn_host("135790");
        let session = connect(
            addr.clone(),
            "135790".into(),
            temp_identity_dir("roundtrip"),
        )
        .expect("回环握手应成功");
        assert_eq!(session.peer_addr(), addr);
        assert_eq!(session.epoch(), 1);
        assert_eq!(
            session.session_id_hex().len(),
            8,
            "session_id 为 4 字节 hex"
        );
        assert!(session
            .session_id_hex()
            .chars()
            .all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn connect_no_pin_roundtrip() {
        let addr = spawn_host("");
        let session =
            connect(addr, String::new(), temp_identity_dir("no-pin")).expect("无 PIN 握手应成功");
        assert_eq!(session.session_id_hex().len(), 8);
    }

    #[test]
    fn connect_invalid_pin_rejected() {
        let err = connect(
            "127.0.0.1:49313".into(),
            "12".into(),
            temp_identity_dir("bad-pin"),
        )
        .unwrap_err();
        assert_eq!(err.code(), error_codes::generic(error_codes::DOMAIN_SYS));
    }

    #[test]
    fn connect_unreachable_host_returns_network_error() {
        // 49314 无监听：握手 3s 超时归入网络域错误码。
        let err = connect(
            "127.0.0.1:49314".into(),
            String::new(),
            temp_identity_dir("unreachable"),
        )
        .unwrap_err();
        assert_eq!(err.code(), error_codes::generic(error_codes::DOMAIN_NET));
    }

    #[test]
    fn list_hosts_returns_snapshot() {
        // mDNS 守护进程可用时应 Ok；窗口下限 250ms。
        let hosts = list_hosts(300).expect("发现应可用");
        // 验证环境未必有 Host 广播，允许空列表；但每条都必须字段完整。
        for h in &hosts {
            assert!(!h.id.is_empty());
            assert!(h.addr.contains(':'), "addr 应形如 ip:port");
            assert!(!h.paired, "配对状态接线前恒 false");
        }
    }

    #[test]
    fn core_version_nonempty() {
        assert!(!core_version().is_empty());
    }

    // ---- 阶段 1b：持久身份接线（Moonlight 式配对；验收核心）----

    /// 身份存储位专用临时目录（tag + 进程 id 区分，防并行互踩；
    /// `load_or_create_at` 缺目录自动创建）。用后由用例清理。
    fn temp_identity_dir(tag: &str) -> String {
        let dir = std::env::temp_dir().join(format!(
            "hermitix-bindings-ident-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir.to_string_lossy().into_owned()
    }

    /// 带信任落账的回环 Host：accept 后按 twin 主机口径落账（握手成功无条件
    /// `mark_mutual` 客户端长期公钥+名——tests_permissions.rs:96 同语义），
    /// 对端指纹经 channel 交回（收指纹 = 落账完成，断言无竞态）。
    /// `rounds` = 接受几次握手（同一 responder/socket 复用——`accept(&self)` 无状态）。
    /// socket 与 [`spawn_host`] 同纪律：先绑定临时端口再 spawn，绑定不依赖线程调度
    /// （原「线程内绑定 + 50ms 睡眠」挡不住 CPU 争抢下的调度延迟，见 spawn_host 注释）。
    fn spawn_recording_host(
        pin: &str,
        rounds: usize,
    ) -> (String, std::sync::mpsc::Receiver<String>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let pin = pin.to_string();
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = socket.local_addr().unwrap().to_string();
        thread::spawn(move || {
            let responder = HandshakeResponder::with_pin(&pin).unwrap();
            for _ in 0..rounds {
                match responder.accept(&socket) {
                    Ok((ctx, _peer, client_name)) => {
                        let fp = TrustStore::fingerprint(&ctx.peer_pubkey);
                        let ok = TrustStore::load()
                            .mark_mutual(&ctx.peer_pubkey, &client_name)
                            .is_ok();
                        assert!(ok, "信任落账应成功");
                        let _ = tx.send(fp);
                    }
                    Err(e) => panic!("recording host accept 失败: {e}"),
                }
            }
        });
        (addr, rx)
    }

    /// 隔离数据根（HERMITIX_DATA_DIR → 临时目录）：信任库路径与默认身份位都派生自
    /// app_data_dir → 此处。静态锁串行改 env 的用例（进程级全局——session 箱
    /// TEST_DATA_DIR_LOCK 同纪律；本箱其余用例不读数据根，无交叉干扰）。
    static DATA_DIR_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn with_isolated_data_dir<T>(f: impl FnOnce(std::path::PathBuf) -> T) -> T {
        let _guard = DATA_DIR_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir =
            std::env::temp_dir().join(format!("hermitix-bindings-data-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var(hermitix_core::paths::DATA_DIR_ENV, &dir);
        let out = f(dir.clone());
        std::env::remove_var(hermitix_core::paths::DATA_DIR_ENV);
        let _ = std::fs::remove_dir_all(&dir);
        out
    }

    /// 阶段 1b 验收核心：同一 identity_dir 两次连接 → 主机信任库**单一记录**。
    /// 「23 条同名重复记录」的回归锚：旧 with_pin ephemeral 身份每连接新公钥 →
    /// 新指纹 → 新记录；持久身份 → 同指纹 → mark_mutual 幂等更新。
    #[test]
    fn connect_same_identity_dir_yields_single_trust_record() {
        with_isolated_data_dir(|_data_dir| {
            let ident_dir = temp_identity_dir("same-dir");
            // 预建身份取期望指纹（connect 在同目录加载/复用的是同一身份）。
            let expected_fp = {
                let ident = DeviceIdentity::load_or_create_at(std::path::Path::new(&ident_dir))
                    .expect("预建身份应成功");
                TrustStore::fingerprint(&ident.public_bytes())
            };
            let (addr, rx) = spawn_recording_host("135790", 2);
            let s1 = connect(addr.clone(), "135790".into(), ident_dir.clone())
                .expect("第 1 次连接应成功");
            let fp1 = rx.recv().expect("第 1 次信任落账应完成");
            let s2 = connect(addr, "135790".into(), ident_dir.clone()).expect("第 2 次连接应成功");
            let fp2 = rx.recv().expect("第 2 次信任落账应完成");
            drop(s1);
            drop(s2);
            assert_eq!(fp1, expected_fp, "指纹 = 身份公钥指纹");
            assert_eq!(fp1, fp2, "指纹跨连接稳定（持久身份）");
            let store = TrustStore::load();
            assert_eq!(
                store.len(),
                1,
                "同一 identity_dir 两次连接 → 主机信任库单一记录"
            );
            assert!(store.has_record_by_fingerprint(&expected_fp));
            let _ = std::fs::remove_dir_all(&ident_dir);
        });
    }

    /// 空 identity_dir = 回落 app_data_dir 默认位（桌面便携红线不变）：
    /// connect 成功且 identity.key 落默认数据根。
    #[test]
    fn connect_empty_identity_dir_falls_back_to_default_dir() {
        with_isolated_data_dir(|data_dir| {
            let ident_dir = temp_identity_dir("empty-dir");
            let _ = std::fs::remove_dir_all(&ident_dir);
            let addr = spawn_host("");
            let session = connect(addr, String::new(), String::new())
                .expect("空 identity_dir 应回落默认位并连接成功");
            drop(session);
            let default_identity = hermitix_core::paths::identity_path();
            assert!(
                default_identity.starts_with(&data_dir),
                "默认身份位应在隔离数据根下: {default_identity:?}"
            );
            assert!(default_identity.is_file(), "回落应落盘 identity.key");
        });
    }

    /// 不同 identity_dir = 两份独立身份：主机信任库**两条记录**（指纹互异）。
    #[test]
    fn connect_different_identity_dirs_yield_two_trust_records() {
        with_isolated_data_dir(|_data_dir| {
            let dir_a = temp_identity_dir("two-dirs-a");
            let dir_b = temp_identity_dir("two-dirs-b");
            let (addr, rx) = spawn_recording_host("135790", 2);
            let s1 =
                connect(addr.clone(), "135790".into(), dir_a.clone()).expect("dir A 连接应成功");
            let fp_a = rx.recv().expect("dir A 信任落账应完成");
            let s2 = connect(addr, "135790".into(), dir_b.clone()).expect("dir B 连接应成功");
            let fp_b = rx.recv().expect("dir B 信任落账应完成");
            drop(s1);
            drop(s2);
            assert_ne!(fp_a, fp_b, "两目录 = 两身份，指纹必互异");
            let store = TrustStore::load();
            assert_eq!(store.len(), 2, "不同 identity_dir → 主机信任库两条记录");
            assert!(store.has_record_by_fingerprint(&fp_a));
            assert!(store.has_record_by_fingerprint(&fp_b));
            let _ = std::fs::remove_dir_all(&dir_a);
            let _ = std::fs::remove_dir_all(&dir_b);
        });
    }
}
