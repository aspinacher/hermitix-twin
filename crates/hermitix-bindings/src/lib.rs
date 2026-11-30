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

use hermitix_core::HermitixError;
use hermitix_discovery::Discoverer;
use hermitix_session::{HandshakeInitiator, SessionContext};
use std::net::UdpSocket;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// mDNS 轮询窗口的下限/上限（毫秒）：下限保证有应答时间，上限防原生壳误传超大值。
const LIST_HOSTS_MIN_MS: u64 = 250;
const LIST_HOSTS_MAX_MS: u64 = 10_000;
/// 轮询间隔：mDNS 应答到达后即可在下一轮 poll 出现。
const LIST_HOSTS_POLL_MS: u64 = 250;

// FFI 错误码（稳定 u16；家族划分见 hermitix-core/src/error.rs 的域）。
// 注：完整 ErrorCode 枚举属 hermitix-proto（M1-T01 草案见《模块与接口》§9），
// 此处按同一家族段给出门面级映射，proto 落地后整体替换。
const CODE_INVALID_ARGUMENT: u16 = 0x0002;
const CODE_PROTOCOL: u16 = 0x2002;
/// 配对码错误（0x2003：协议家族下的 PIN 校验失败，原生壳可按码区分提示文案）。
const CODE_PIN_MISMATCH: u16 = 0x2003;
const CODE_CAPTURE: u16 = 0x3001;
const CODE_ENCODE: u16 = 0x3002;
const CODE_DECODE: u16 = 0x3003;
const CODE_MEDIA: u16 = 0x3004;
const CODE_CONFIG: u16 = 0x4001;
const CODE_DISCOVERY: u16 = 0x5001;
const CODE_INPUT: u16 = 0x6001;
const CODE_NETWORK: u16 = 0x8001;

/// 跨 FFI 错误对象（UDL `[Error] interface`：成员方法=变体，参数=变体字段）。
///
/// 每个变体携带稳定 `code`（u16，家族码段）与可读 `message`；原生壳按变体类型
/// 分流（Swift/Kotlin `switch`/`when` 直分），`code` 供日志与跨版本对齐。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HermitixFfiError {
    /// 无效参数（0x0002 段）。
    InvalidArgument { code: u16, message: String },
    /// 协议错误（0x2002 段）。
    Protocol { code: u16, message: String },
    /// 捕获错误（0x3001 段）。
    Capture { code: u16, message: String },
    /// 编码错误（0x3002 段）。
    Encode { code: u16, message: String },
    /// 解码错误（0x3003 段）。
    Decode { code: u16, message: String },
    /// 媒体子系统错误（0x3004 段）。
    Media { code: u16, message: String },
    /// 配置错误（0x4001 段）。
    Config { code: u16, message: String },
    /// 设备发现错误（0x5001 段）。
    Discovery { code: u16, message: String },
    /// 输入注入错误（0x6001 段）。
    Input { code: u16, message: String },
    /// 网络错误（0x8001 段）。
    Network { code: u16, message: String },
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
            | Self::Network { code, .. } => *code,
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
            | Self::Network { message, .. } => message.clone(),
        }
    }

    fn invalid_argument(message: impl Into<String>) -> Self {
        Self::InvalidArgument { code: CODE_INVALID_ARGUMENT, message: message.into() }
    }
    fn protocol(message: impl Into<String>) -> Self {
        Self::Protocol { code: CODE_PROTOCOL, message: message.into() }
    }
    fn capture(message: impl Into<String>) -> Self {
        Self::Capture { code: CODE_CAPTURE, message: message.into() }
    }
    fn encode(message: impl Into<String>) -> Self {
        Self::Encode { code: CODE_ENCODE, message: message.into() }
    }
    fn decode(message: impl Into<String>) -> Self {
        Self::Decode { code: CODE_DECODE, message: message.into() }
    }
    fn media(message: impl Into<String>) -> Self {
        Self::Media { code: CODE_MEDIA, message: message.into() }
    }
    fn config(message: impl Into<String>) -> Self {
        Self::Config { code: CODE_CONFIG, message: message.into() }
    }
    fn discovery(message: impl Into<String>) -> Self {
        Self::Discovery { code: CODE_DISCOVERY, message: message.into() }
    }
    fn input(message: impl Into<String>) -> Self {
        Self::Input { code: CODE_INPUT, message: message.into() }
    }
    fn network(message: impl Into<String>) -> Self {
        Self::Network { code: CODE_NETWORK, message: message.into() }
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
        match e {
            HermitixError::Capture(m) => Self::capture(format!("捕获错误: {m}")),
            HermitixError::Encode(m) => Self::encode(format!("编码错误: {m}")),
            HermitixError::Decode(m) => Self::decode(format!("解码错误: {m}")),
            HermitixError::Media(m) => Self::media(format!("媒体子系统错误: {m}")),
            HermitixError::Network(m) => Self::network(format!("网络错误: {m}")),
            HermitixError::Input(m) => Self::input(format!("输入注入错误: {m}")),
            HermitixError::Discovery(m) => Self::discovery(format!("设备发现错误: {m}")),
            HermitixError::Config(m) => Self::config(format!("配置错误: {m}")),
            HermitixError::Protocol(m) => Self::protocol(format!("协议错误: {m}")),
            HermitixError::PinMismatch => Self::Protocol {
                code: CODE_PIN_MISMATCH,
                message: "配对码不一致，握手被拒绝".into(),
            },
            // v0.4.3：互信失效/配对码轮换——同 Protocol 域，消息原文透出
            // （含「重新配对」指引，供壳层直接展示）。
            HermitixError::TrustRevoked(m) => Self::protocol(format!("互信失效: {m}")),
            HermitixError::InvalidArgument(m) => {
                Self::invalid_argument(format!("无效参数: {m}"))
            }
        }
    }
}

impl From<HermitixFfiError> for HermitixError {
    /// 反向映射仅保留域语义（不还原具体 message），供 Rust 侧测试与未来回调用。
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

/// 会话句柄（UDL `interface`，object 语义）。
pub struct Session {
    ctx: SessionContext,
    peer: String,
    /// 保留握手 socket：后续里程碑的媒体/输入通道复用同一 UDP 通道。
    #[allow(dead_code)]
    socket: Arc<UdpSocket>,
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

    /// 协商代次（当前恒 1）。
    pub fn epoch(&self) -> u64 {
        self.ctx.epoch as u64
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
    let mut discoverer = Discoverer::start()?;
    let deadline = Instant::now() + timeout;
    let mut entries: Vec<DeviceEntry> = Vec::new();
    loop {
        for d in discoverer.poll()? {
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
pub fn connect(addr: String, pin: String) -> Result<Arc<Session>, HermitixFfiError> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    let initiator = HandshakeInitiator::with_pin(pin.trim())?;
    let ctx = initiator.handshake(&socket, &addr, "绑定客户端")?;
    Ok(Arc::new(Session { ctx, peer: addr, socket: Arc::new(socket) }))
}

/// Rust core 版本。
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hermitix_session::HandshakeResponder;
    use std::thread;

    /// 起一个回环 Host，返回其地址；线程随测试进程结束（守护线程）。
    fn spawn_host(pin: &str, port: u16) -> String {
        let responder = HandshakeResponder::with_pin(pin).unwrap();
        let socket = UdpSocket::bind(format!("127.0.0.1:{port}")).unwrap();
        thread::spawn(move || {
            let _ = responder.accept(&socket);
        });
        format!("127.0.0.1:{port}")
    }

    #[test]
    fn error_code_mapping_is_stable() {
        assert_eq!(HermitixFfiError::from(HermitixError::Capture("x".into())).code(), 0x3001);
        assert_eq!(HermitixFfiError::from(HermitixError::Network("x".into())).code(), 0x8001);
        assert_eq!(
            HermitixFfiError::from(HermitixError::InvalidArgument("x".into())).code(),
            0x0002
        );
        let e = HermitixFfiError::from(HermitixError::Discovery("mDNS 挂了".into()));
        assert_eq!(e.code(), 0x5001);
        assert!(e.message().contains("mDNS"));
        // 反向映射保留域语义。
        assert!(matches!(HermitixError::from(e), HermitixError::Discovery(_)));
    }

    #[test]
    fn connect_roundtrip_on_loopback() {
        let addr = spawn_host("135790", 49311);
        thread::sleep(Duration::from_millis(50));
        let session = connect(addr.clone(), "135790".into()).expect("回环握手应成功");
        assert_eq!(session.peer_addr(), addr);
        assert_eq!(session.epoch(), 1);
        assert_eq!(session.session_id_hex().len(), 8, "session_id 为 4 字节 hex");
        assert!(session.session_id_hex().chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn connect_no_pin_roundtrip() {
        let addr = spawn_host("", 49312);
        thread::sleep(Duration::from_millis(50));
        let session = connect(addr, String::new()).expect("无 PIN 握手应成功");
        assert_eq!(session.session_id_hex().len(), 8);
    }

    #[test]
    fn connect_invalid_pin_rejected() {
        let err = connect("127.0.0.1:49313".into(), "12".into()).unwrap_err();
        assert_eq!(err.code(), CODE_INVALID_ARGUMENT);
    }

    #[test]
    fn connect_unreachable_host_returns_network_error() {
        // 49314 无监听：握手 3s 超时归入网络域错误码。
        let err = connect("127.0.0.1:49314".into(), String::new()).unwrap_err();
        assert_eq!(err.code(), CODE_NETWORK);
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
}