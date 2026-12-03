//! 会话握手：X25519 密钥交换 + PIN 知识因子 + 会话密钥建立 + 配对校验往返。
//!
//! 包格式（UDP，前 4 字节均为 FRAME_MAGIC="HXP1"）：
//! - HELLO     : tag=H | client_pub[32] | salt[16] | name_len[1] | name[name_len] [| flags[1]]
//!   （name_len=0 或总长=53 的旧格式 = 无设备名，兼容解析；
//!   v0.4.3 起尾字节 flags bit0=TRUST_FAST_REQ 请求互信免 PIN 快速通道）
//! - HELLO_ACK : tag=R | host_pub[32]   | session[4] [| state[1] [| flags[1]]]
//!   （M4-A：v0.3.5 起尾部附 1 字节主机会话状态；v0.4.3 再附 1 字节 flags，
//!   bit0=TRUST_FAST_ACK 主机确认快速通道。旧格式仍被完整解析——旧客户端
//!   只检查最小长度，额外字节被忽略）
//! - VERIFY    : tag=V | AEAD(input_key, b"HXVERIFY", AAD=b"HXP1-VERIFY", seq=0)   （PIN 路径）
//! - VERIFY_OK : tag=K | AEAD(av_key,   b"HXOK",     AAD=b"HXP1-VERIFY-OK", seq=0)
//! - TRUST_OK  : tag=T | AEAD(input_key, b"HXTOK", AAD=b"HXP1-TRUST-OK", seq=0)   （信任路径）
//! - TRUST_OK_ACK: tag=A | AEAD(av_key, b"HXTOK",  AAD=b"HXP1-TRUST-OK-ACK", seq=0)
//! - AUTH_FAIL : tag=F（明文 1 字节标记）
//!
//! PIN 不在线上传输：双方各自用本地 PIN 参与 HKDF 派生（salt' = SHA256(salt || pin)）。
//! 配对校验往返（VERIFY）：ACK 之后发起方用派生密钥发校验密文，响应方解开才回
//! VERIFY_OK——**两端 PIN 不一致时发起方在握手期即收到 PinMismatch**，
//! 而不是等到首帧 AEAD 失败黑屏（评审 B-1）。
//!
//! 信任模式（v0.4.3 互信机制）：互信设备重连时客户端 HELLO 置 TRUST_FAST_REQ，
//! 主机按信任库（fp(client_pub) 命中 Mutual）决定是否置 TRUST_OK 快速通道——
//! 双方以 `hxp-v1t/*` 标签派生会话钥（不含 PIN），一次 TRUST_OK 令牌往返确认，
//! **全程不接触配对码**；主机不置确认位则客户端自动回落 PIN + VERIFY（§9.1 互连矩阵）。

pub mod trust;
pub mod identity;

pub use identity::DeviceIdentity;
pub use trust::{TrustCheck, TrustLevel, TrustStore, TrustedDevice};

/// 测试专用：本 crate 单测二进制内所有改动 `HERMITIX_DATA_DIR` 的用例
/// （trust.rs 持久化往返 / identity.rs 身份落盘）共用此锁串行——环境变量
/// 是进程级全局，并行设置互相覆盖会让隔离断言误判（2026-11-30 事故纪律）。
#[cfg(test)]
pub(crate) static TEST_DATA_DIR_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

use hermitix_crypto::{AeadContext, CipherKind};
use hermitix_core::{
    negotiate_version, HermitixError, Result, FRAME_MAGIC, PROTOCOL_VERSION,
    PROTOCOL_VERSION_LEGACY,
};
use hermitix_crypto::{
    derive_session_keys, derive_session_keys_trusted, random_salt, SessionKeys,
};
use sha2::{Digest, Sha256};
use std::net::UdpSocket;
use std::time::Duration;

const HELLO_TAG: u8 = b'H';
const ACK_TAG: u8 = b'R';
const VERIFY_TAG: u8 = b'V';
const VERIFY_OK_TAG: u8 = b'K';
/// 信任模式（快速通道）确认帧：替代 VERIFY 的一次 AEAD 令牌往返。
const TRUST_OK_TAG: u8 = b'T';
const TRUST_OK_ACK_TAG: u8 = b'A';
const AUTH_FAIL_TAG: u8 = b'F';
/// 旧格式 HELLO 长度（无设备名）。
const HELLO_LEN: usize = 4 + 1 + 32 + 16;
/// 含 name_len 字节的最小 HELLO 长度。
const HELLO_NAMED_MIN: usize = HELLO_LEN + 1;
const ACK_LEN: usize = 4 + 1 + 32 + 4;
/// ACK + M4-A 尾部状态字节（v0.3.5 起 Host 总是发这个长度）。
const ACK_STATE_LEN: usize = ACK_LEN + 1;
/// ACK + v0.4.3 尾部 flags 字节（新 Host 总是发这个长度；旧客户端按 42 字节解析）。
const ACK_FLAGS_LEN: usize = ACK_STATE_LEN + 1;
/// ACK + v0.6 尾部协议版本字节（新 Host 总是发这个长度；旧客户端忽略）。
const ACK_VERSION_LEN: usize = ACK_FLAGS_LEN + 1;
/// ACK + v0.8 尾部主机输入能力字节（组合工具条预提示；见
/// [`ACK_INPUT_CAP_FLAG_NO_WIN`]）。旧客户端按 44 字节解析，本字节被忽略。
const ACK_INPUT_LEN: usize = ACK_VERSION_LEN + 1;
/// HELLO flags bit0：客户端请求互信免 PIN 快速通道（权威判定在主机查库）。
const HELLO_FLAG_TRUST_REQ: u8 = 0x01;
/// ACK flags bit0：主机确认快速通道（信任库命中 Mutual，按 hxp-v1t/* 派生）。
const ACK_FLAG_TRUST_ACK: u8 = 0x01;
/// HELLO 客户端能力位 bit0（v0.7，R1 HDR）：客户端支持 HEVC Main10 解码 +
/// HDR 呈现链。旧客户端无该尾字节 = 0（主机按 8bit SDR 链推流——发送门）。
pub const HELLO_CAP_FLAG_HEVC: u8 = 0x01;
/// ACK 尾部主机输入能力位（v0.8 按键映射 P4 收尾）：bit0 = 主机侧**一定不可
/// 注入 WIN 修饰**（协议字典缺位/平台无 Super 键）。主机据此让客户端组合
/// 工具条预置灰化 Win 系按钮（Win+D / Win+L / Win+Tab），用户不再逐个发送
/// 去撞 Nack。缺失该尾字节 = 0（无预置不支持，全部可发；OS 级吞键仍由
/// Nack 运行期兜底，与设计 4.7 一致）。
pub const ACK_INPUT_CAP_FLAG_NO_WIN: u8 = 0x01;
const HANDSHAKE_TIMEOUT_MS: u64 = 3000;
/// 配对校验往返：单次等待与重试次数（UDP 丢包容忍）。
const VERIFY_TIMEOUT_MS: u64 = 1000;
const VERIFY_RETRIES: u32 = 3;
/// 设备名最大字节数（UTF-8）。
const NAME_MAX: usize = 48;

const VERIFY_PLAINTEXT: &[u8] = b"HXVERIFY";
const VERIFY_OK_PLAINTEXT: &[u8] = b"HXOK";
const VERIFY_AAD: &[u8] = b"HXP1-VERIFY";
const VERIFY_OK_AAD: &[u8] = b"HXP1-VERIFY-OK";
/// 信任模式令牌（TRUST_OK 往返）：语义=「配对码校验通过后不再校验配对码」
/// 的线上化——校验对象从共享秘密换成身份绑定（设计 §4.3）。
const TRUST_OK_PLAINTEXT: &[u8] = b"HXTOK";
const TRUST_OK_AAD: &[u8] = b"HXP1-TRUST-OK";
const TRUST_OK_ACK_AAD: &[u8] = b"HXP1-TRUST-OK-ACK";

/// 把随机盐与 PIN 混合成派生盐：SHA256(salt || pin_bytes)。
/// PIN 为空时退化为 SHA256(salt)，与无 PIN 模式一致。
fn pin_salt(salt: &[u8], pin: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(salt);
    if !pin.is_empty() {
        hasher.update(pin.as_bytes());
    }
    hasher.finalize().into()
}

/// 清洗设备名：去控制字符、按字符边界截断到 NAME_MAX 字节。
fn sanitize_name(name: &str) -> Vec<u8> {
    let cleaned: String = name.chars().filter(|c| !c.is_control()).collect();
    let mut bytes = cleaned.as_bytes().to_vec();
    if bytes.len() > NAME_MAX {
        let mut cut = NAME_MAX;
        while cut > 0 && (bytes[cut] & 0xC0) == 0x80 { cut -= 1; } // 不切 UTF-8 多字节
        bytes.truncate(cut);
    }
    bytes
}

fn verify_ctx(key: [u8; 32], session_id: [u8; 4]) -> AeadContext {
    AeadContext::new(CipherKind::Aes256Gcm, key, session_id)
}

/// 建立好的会话上下文（双方对称）。不派生 Debug：含密钥材料，禁止进日志。
#[derive(Clone)]
pub struct SessionContext {
    pub session_id: [u8; 4],
    pub epoch: u32,
    pub keys: SessionKeys,
    /// 对端公钥（供信任库校验指纹）。
    pub peer_pubkey: [u8; 32],
    /// 协商后的线上协议版本（v0.6）：min(本端, 对端)，低版本端显式降级。
    /// 下游据此门控 Chord/Touch/Nack/FrameMeta 等新结构的发送与解析。
    pub protocol_version: u8,
    /// 对端能力位（v0.7，R1 HDR）：bit0 = HEVC Main10 解码能力
    /// （[`HELLO_CAP_FLAG_HEVC`]）。主机侧 = HELLO 尾部能力字节（缺失 = 0，
    /// 旧客户端按 8bit SDR 推流）；客户端侧恒 0（主机不消费该语义）。
    pub peer_caps: u8,
}

impl SessionContext {
    pub fn av_key(&self) -> [u8; 32] { self.keys.av }
    pub fn input_key(&self) -> [u8; 32] { self.keys.input }
    /// 对端是否支持 HEVC Main10 解码（R1 HDR 发送门的必要条件之一）。
    pub fn peer_supports_hevc(&self) -> bool {
        self.peer_caps & HELLO_CAP_FLAG_HEVC != 0
    }
}

/// 主机会话状态（M4-A 远程登录，v0.3.5）：ACK 尾部 1 字节回传给客户端，
/// 客户端据此在「主机桌面不可见」（RDP 占用/锁屏安全桌面）时给出登录引导
/// （M4-B），而不是静默推纯色画面让用户以为应用坏了。
///
/// 语义裁决：字节缺失（旧主机 41 字节 ACK）= [`Available`](HostSessionState::Available)
/// ——保持旧行为不回归；未知字节 = [`Unknown`](HostSessionState::Unknown)
/// ——保守引导，不把探测失败当"可用"。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostSessionState {
    /// 本地控制台会话、桌面正常输出（推流可用）。
    Available,
    /// RDP 远程会话：主机桌面被远控客户端占用/最小化即冻屏，桌面复制受限。
    RdpRemote,
    /// 锁屏 / 安全桌面（UAC、登录界面）：桌面不输出真实内容。
    SecureDesktop,
    /// 探测不可用或状态未知（保守引导）。
    Unknown,
}

impl HostSessionState {
    /// 状态 → 线上字节（与 from_byte 往返一致，未知码只出不进）。
    pub fn to_byte(self) -> u8 {
        match self {
            HostSessionState::Available => 0x00,
            HostSessionState::RdpRemote => 0x01,
            HostSessionState::SecureDesktop => 0x02,
            HostSessionState::Unknown => 0x03,
        }
    }

    /// 线上字节 → 状态；约定外字节一律 Unknown（宁可多引导，不误报可用）。
    pub fn from_byte(b: u8) -> Self {
        match b {
            0x00 => HostSessionState::Available,
            0x01 => HostSessionState::RdpRemote,
            0x02 => HostSessionState::SecureDesktop,
            _ => HostSessionState::Unknown,
        }
    }

    /// 主机是否需要引导用户恢复桌面（不可用/未知都引导）。
    pub fn needs_guidance(self) -> bool {
        !matches!(self, HostSessionState::Available)
    }

    /// 客户端引导卡片用一句话原因（M4-B 文案单点映射）。
    pub fn reason(self) -> &'static str {
        match self {
            HostSessionState::Available => "主机桌面正常",
            HostSessionState::RdpRemote => "主机正处于 RDP 远程会话——若对端远控窗口被最小化，主机桌面将被冻结（画面停更）",
            HostSessionState::SecureDesktop => "主机已锁屏或显示安全桌面（UAC/登录界面）——桌面不输出真实内容",
            HostSessionState::Unknown => "无法确认主机桌面状态（主机未回报会话状态）",
        }
    }
}

/// 从 ACK 帧解析可选尾部状态字节（M4-A）。
/// `n` = 实际收到的字节数；`n < ACK_STATE_LEN`（旧主机）= Available，
/// 保持与旧主机互联时的既有行为（无引导卡片）。
fn parse_ack_state(buf: &[u8], n: usize) -> HostSessionState {
    if n < ACK_STATE_LEN {
        HostSessionState::Available
    } else {
        HostSessionState::from_byte(buf[ACK_LEN])
    }
}

/// 从 ACK 帧解析可选尾部 flags 字节（v0.4.3 信任模式）。
/// `n < ACK_FLAGS_LEN`（旧主机/未启用）= 0（无确认位 → 客户端回落 PIN 路径）。
fn parse_ack_flags(buf: &[u8], n: usize) -> u8 {
    if n < ACK_FLAGS_LEN {
        0
    } else {
        buf[ACK_STATE_LEN]
    }
}

/// 从 ACK 帧解析可选尾部协议版本字节（v0.6）。
/// `n < ACK_VERSION_LEN`（旧主机）= LEGACY；声称 0 视为无效按 LEGACY。
fn parse_ack_version(buf: &[u8], n: usize) -> u8 {
    if n < ACK_VERSION_LEN {
        PROTOCOL_VERSION_LEGACY
    } else {
        let claimed = buf[ACK_FLAGS_LEN];
        if claimed == 0 { PROTOCOL_VERSION_LEGACY } else { claimed }
    }
}

/// 从 ACK 帧解析可选尾部主机输入能力字节（v0.8 按键映射 P4 收尾）。
/// `n < ACK_INPUT_LEN`（旧主机）= 0（无预置不支持，全部可发）。
fn parse_ack_input_caps(buf: &[u8], n: usize) -> u8 {
    if n < ACK_INPUT_LEN {
        0
    } else {
        buf[ACK_VERSION_LEN]
    }
}

/// 从 HELLO 帧解析可选尾部协议版本字节（v0.6）：flags 位次之后的第 2 个尾字节。
/// `n <= name_end + 1`（旧客户端：无尾字节或仅有 flags）= LEGACY；声称 0 视为无效。
fn parse_hello_version(buf: &[u8], n: usize, name_end: usize) -> u8 {
    if n <= name_end + 1 {
        PROTOCOL_VERSION_LEGACY
    } else {
        let claimed = buf[name_end + 1];
        if claimed == 0 { PROTOCOL_VERSION_LEGACY } else { claimed }
    }
}

/// 从 HELLO 帧解析可选尾部客户端能力字节（v0.7，R1 HDR）：flags/version
/// 位次之后的第 3 个尾字节。`n <= name_end + 2`（旧客户端 / 未上报能力）= 0
/// ——主机按 8bit SDR 链推流（发送门，向旧客户端透明）。
fn parse_hello_caps(buf: &[u8], n: usize, name_end: usize) -> u8 {
    if n <= name_end + 2 {
        0
    } else {
        buf[name_end + 2]
    }
}

/// 握手完整结果（v0.4.3）：会话上下文 + 主机回报的会话状态 + 是否走了免 PIN
/// 快速通道（客户端据此刷新互信账本的 `last_verified`）。
pub struct HandshakeOutcome {
    pub ctx: SessionContext,
    pub host_state: HostSessionState,
    /// true = 信任模式快速通道（全程未接触配对码）。
    pub fast_path: bool,
    /// 主机回报的输入能力位（v0.8，组合工具条预提示）：bit0 =
    /// [`ACK_INPUT_CAP_FLAG_NO_WIN`] = 主机侧 WIN 修饰一定不可注入。
    /// 旧主机缺失该尾字节 = 0（无预置不支持）。
    pub host_input_caps: u8,
}

/// 握手发起方（Client）。
pub struct HandshakeInitiator {
    identity: DeviceIdentity,
    salt: [u8; 16],
    pin: String,
    /// 是否在 HELLO 请求快速通道（v0.4.3）。仅「本机信任库有该主机 Mutual
    /// 记录」时置位；权威判定在主机侧查库，伪造标志无意义（§6.2-2）。
    trust_fast: bool,
    /// HELLO 尾部客户端能力位（v0.7，R1 HDR）。v0.7 提交 C（客户端 HDR 回放）
    /// 起置 [`HELLO_CAP_FLAG_HEVC`]；此前恒 0——对旧主机透明。
    client_caps: u8,
}

impl HandshakeInitiator {
    /// 无 PIN 模式（兼容旧调用）：**临时身份**，不落盘。
    pub fn new() -> Result<Self> { Self::with_pin("") }

    /// 带 PIN 模式：**临时身份**（bench/e2e/单测用，不落盘、不锚定互信）。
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
            client_caps: 0,
        })
    }

    /// 请求互信免 PIN 快速通道（v0.4.3）：主机确认则全程不接触配对码，
    /// 未确认自动回落 PIN + VERIFY（对旧主机/未互信主机透明）。
    pub fn with_trust_fast(mut self, on: bool) -> Self {
        self.trust_fast = on;
        self
    }

    /// 上报客户端能力位（v0.7，R1 HDR）：按位或叠加（当前仅
    /// [`HELLO_CAP_FLAG_HEVC`]）。旧主机多收的尾字节被安全忽略。
    pub fn with_client_caps(mut self, caps: u8) -> Self {
        self.client_caps |= caps;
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
    pub fn handshake(&self, socket: &UdpSocket, host: &str, client_name: &str) -> Result<SessionContext> {
        self.handshake_with_state(socket, host, client_name)
            .map(|(ctx, _state)| ctx)
    }

    /// 握手 + 主机回报的会话状态（M4-A，v0.3.5）：见 [`HostSessionState`]。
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

    /// 完整握手（v0.4.3）：见 [`HandshakeOutcome`]——`fast_path` 标志供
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
        // v0.4.3：尾字节 flags（bit0=快速通道请求）。
        // v0.6：再加尾字节协议版本——新客户端恒附两尾字节（flags 恒存在，
        // 便于主机按位次解析版本）；旧主机多收的 1 字节被安全忽略。
        // v0.7：再加尾字节客户端能力位（R1 HDR）——旧主机/旧客户端均透明。
        hello.push(if self.trust_fast { HELLO_FLAG_TRUST_REQ } else { 0 });
        hello.push(PROTOCOL_VERSION);
        hello.push(self.client_caps);
        socket.send_to(&hello, host)
            .map_err(|e| HermitixError::Network(format!("发送 HELLO 失败: {e}")))?;

        socket.set_read_timeout(Some(std::time::Duration::from_millis(HANDSHAKE_TIMEOUT_MS)))
            .map_err(|e| HermitixError::Network(e.to_string()))?;
        let mut buf = [0u8; 256];
        let (n, _) = socket.recv_from(&mut buf)
            .map_err(|e| HermitixError::Network(format!("等待 ACK 失败: {e}")))?;
        if n < ACK_LEN || buf[..4] != FRAME_MAGIC || buf[4] != ACK_TAG {
            return Err(HermitixError::Protocol("收到非法握手响应".into()));
        }
        let mut host_pub = [0u8; 32];
        host_pub.copy_from_slice(&buf[5..37]);
        let mut session_id = [0u8; 4];
        session_id.copy_from_slice(&buf[37..41]);
        // M4-A：ACK 尾部可选状态字节（缺失 = 旧主机，按 Available 保持旧行为）。
        let host_session_state = parse_ack_state(&buf, n);
        // v0.4.3：ACK 尾部可选 flags——主机确认快速通道才置位。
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
        let ctx = SessionContext { session_id, epoch: 1, keys, peer_pubkey: host_pub, protocol_version: negotiated, peer_caps: 0 };

        if fast_path {
            // 信任模式：一次 AEAD 令牌往返确认双方密钥一致（替代 VERIFY 的
            // 快速通道确认）——fail-fast，全程不接触配对码。
            self.trust_round(socket, &ctx, host)?;
            tracing::info!(session_id = ?session_id, protocol = negotiated, "握手完成（Client，互信快速通道免配对码）");
            return Ok(HandshakeOutcome { ctx, host_state: host_session_state, fast_path, host_input_caps });
        }

        // PIN 路径：配对校验往返——用派生的 input_key 封校验密文，等响应方
        // 用同一密钥解开。
        let mut vctx = verify_ctx(ctx.input_key(), session_id);
        let (ct, seq) = vctx.encrypt(VERIFY_PLAINTEXT, VERIFY_AAD)
            .map_err(|e| HermitixError::Protocol(format!("构造配对校验失败: {e}")))?;
        let mut verify = Vec::with_capacity(6 + ct.len());
        verify.extend_from_slice(&FRAME_MAGIC);
        verify.push(VERIFY_TAG);
        verify.extend_from_slice(&ct);

        for _ in 0..VERIFY_RETRIES {
            socket.send_to(&verify, host)
                .map_err(|e| HermitixError::Network(format!("发送配对校验失败: {e}")))?;
            match socket.recv_from(&mut buf) {
                Ok((n, _)) if n >= 5 && buf[..4] == FRAME_MAGIC => match buf[4] {
                    VERIFY_OK_TAG => {
                        // 响应方已用它的 input_key 解开校验（密钥一致=PIN 一致）；
                        // 再用 av_key 解它的回执，双保险。
                        let okctx = verify_ctx(ctx.av_key(), session_id);
                        return match okctx.decrypt_at(&buf[5..n], VERIFY_OK_AAD, seq) {
                            Ok(p) if p == VERIFY_OK_PLAINTEXT => {
                                tracing::info!(session_id = ?session_id, pin = !self.pin.is_empty(), "握手完成（Client，配对校验通过）");
                                Ok(HandshakeOutcome { ctx, host_state: host_session_state, fast_path: false, host_input_caps })
                            }
                            _ => Err(HermitixError::PinMismatch),
                        };
                    }
                    AUTH_FAIL_TAG => return Err(HermitixError::PinMismatch),
                    _ => { /* 非握手包（如迟到的旧流量）：继续等 */ }
                },
                Ok(_) => { /* 过短包：继续等 */ }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut => { /* 重发 */ }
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
    fn trust_round(
        &self,
        socket: &UdpSocket,
        ctx: &SessionContext,
        host: &str,
    ) -> Result<()> {
        let mut tctx = verify_ctx(ctx.input_key(), ctx.session_id);
        let (ct, seq) = tctx.encrypt(TRUST_OK_PLAINTEXT, TRUST_OK_AAD)
            .map_err(|e| HermitixError::Protocol(format!("构造信任令牌失败: {e}")))?;
        let mut tok = Vec::with_capacity(6 + ct.len());
        tok.extend_from_slice(&FRAME_MAGIC);
        tok.push(TRUST_OK_TAG);
        tok.extend_from_slice(&ct);

        let mut buf = [0u8; 256];
        for _ in 0..VERIFY_RETRIES {
            socket.send_to(&tok, host)
                .map_err(|e| HermitixError::Network(format!("发送信任令牌失败: {e}")))?;
            match socket.recv_from(&mut buf) {
                Ok((n, _)) if n >= 5 && buf[..4] == FRAME_MAGIC => match buf[4] {
                    TRUST_OK_ACK_TAG => {
                        let okctx = verify_ctx(ctx.av_key(), ctx.session_id);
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
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut => { /* 重发 */ }
                Err(e) => return Err(HermitixError::Network(format!("等待信任通道确认失败: {e}"))),
            }
        }
        Err(HermitixError::Network(format!(
            "等待信任通道确认超时（重试 {VERIFY_RETRIES} 次无响应）——主机可能未开启共享或防火墙拦截"
        )))
    }
}

/// 握手响应方（Host）。
pub struct HandshakeResponder {
    identity: DeviceIdentity,
    pin: String,
    /// M4-A 会话状态探针（v0.3.5）：accept 时取一次附进 ACK 尾部。
    /// None = 未配置探针（bench/e2e 等宿主）：按 Available 回报，
    /// 客户端不弹引导卡片，与旧版行为一致。
    state_probe: Option<fn() -> HostSessionState>,
    /// v0.4.3 信任门：HELLO 带 TRUST_FAST_REQ 时调用，fp(client_pub) 命中
    /// Mutual 才走免 PIN 快速通道。None = 不启用快速通道（一律 PIN 路径，
    /// 旧主机语义）。用 `fn` 指针：responder 跨线程共享，无需生命周期参数。
    trust_gate: Option<fn(&[u8; 32]) -> bool>,
    /// v0.8 输入能力探针（按键映射 P4 收尾）：accept 时取一次附进 ACK
    /// 尾部（bit0 = [`ACK_INPUT_CAP_FLAG_NO_WIN`]）。None = 未配置
    /// （bench/e2e）：按 0 回报（无预置不支持，全部可发）。
    input_caps_probe: Option<fn() -> u8>,
}

impl HandshakeResponder {
    pub fn new() -> Result<Self> { Self::with_pin("") }

    /// 带 PIN 模式：**临时身份**（bench/e2e/单测用，不落盘）。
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
            input_caps_probe: None,
        })
    }

    /// 配置会话状态探针（M4-A，v0.3.5）：每次 accept 时调用一次，
    /// 结果随 ACK 尾部 1 字节回传客户端（驱动 M4-B 登录引导）。
    /// 用 `fn` 指针而非闭包：responder 跨线程共享，无需生命周期参数。
    pub fn with_state_probe(mut self, probe: fn() -> HostSessionState) -> Self {
        self.state_probe = Some(probe);
        self
    }

    /// 配置信任门（v0.4.3）：只有门返回 true 的对端公钥可走免 PIN 快速通道。
    /// 生产实现=「信任库 fp 命中 Mutual 且 level==Mutual」。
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

    /// 本 host 的公钥（供 UI 显示指纹）。
    pub fn public_key(&self) -> [u8; 32] { self.identity.public_bytes() }

    /// 接受握手，返回（会话上下文，对端地址，客户端设备名）。
    ///
    /// 尊重调用方预设的 socket 读超时：默认阻塞等待；常驻 Host 可设置短超时，
    /// 周期性检查停止标志，避免“停止共享”卡在等待 HELLO。
    /// 客户端配对码错误（校验往返解不开）时返回 [`HermitixError::PinMismatch`]，
    /// 主机不会进入串流状态。
    pub fn accept(&self, socket: &UdpSocket) -> Result<(SessionContext, String, String)> {
        let mut buf = [0u8; 512];
        let (n, from) = socket.recv_from(&mut buf)
            .map_err(|e| HermitixError::Network(format!("等待 HELLO 失败: {e}")))?;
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
            client_name = String::from_utf8_lossy(&buf[HELLO_NAMED_MIN..HELLO_NAMED_MIN + declared_len])
                .trim()
                .to_string();
        }
        if client_name.is_empty() { client_name = "未知设备".to_string(); }
        // v0.4.3：设备名之后可选 1 字节 flags（恰好多 1 字节时才解析，
        // 旧客户端帧长不变 → 无 flags → 走 PIN 路径，后向兼容）。
        let name_end = HELLO_NAMED_MIN + declared_len;
        let hello_flags = if n > name_end { buf[name_end] } else { 0 };
        // v0.6：flags 之后可选协议版本字节（新客户端恒附 flags+version 两尾字节；
        // 旧客户端至多 1 尾字节 → LEGACY）。
        let negotiated = negotiate_version(PROTOCOL_VERSION, parse_hello_version(&buf, n, name_end));
        // v0.7：version 之后可选客户端能力字节（R1 HDR 发送门的客户端侧依据；
        // 缺失 = 旧客户端 = 0 = 按 8bit SDR 推流）。
        let client_caps = parse_hello_caps(&buf, n, name_end);

        // 快速通道判定：客户端请求 **且** 本机信任库认这个公钥（Mutual）。
        // 伪造标志无意义——密钥路径由主机选定（§6.2-2）。
        let fast_path = hello_flags & HELLO_FLAG_TRUST_REQ != 0
            && self.trust_gate.is_some_and(|g| g(&client_pub));

        let shared = self.identity.diffie_hellman(client_pub);
        let keys = if fast_path {
            derive_session_keys_trusted(&salt, &shared)
        } else {
            derive_session_keys(&pin_salt(&salt, &self.pin), &shared)
        }
        .map_err(|e| HermitixError::Protocol(format!("派生会话密钥失败: {e}")))?;
        let mut session_id = [0u8; 4];
        session_id.copy_from_slice(&salt[0..4]);

        let mut ack = Vec::with_capacity(ACK_INPUT_LEN);
        ack.extend_from_slice(&FRAME_MAGIC);
        ack.push(ACK_TAG);
        ack.extend_from_slice(&self.identity.public_bytes());
        ack.extend_from_slice(&session_id);
        // M4-A：尾部附主机会话状态（探针未配置 = Available）。旧客户端只按
        // 最小长度解析 ACK，这 1 个额外字节被安全忽略——向后兼容的关键。
        let state = self.state_probe.map_or(HostSessionState::Available, |p| p());
        ack.push(state.to_byte());
        // v0.4.3：再附 flags（确认位）。同样被旧客户端安全忽略。
        ack.push(if fast_path { ACK_FLAG_TRUST_ACK } else { 0 });
        // v0.6：再附协议版本字节（新客户端按位次协商；旧客户端安全忽略）。
        ack.push(PROTOCOL_VERSION);
        // v0.8：再附主机输入能力位（组合工具条预提示；旧客户端安全忽略）。
        let input_caps = self.input_caps_probe.map_or(0, |p| p());
        ack.push(input_caps);
        socket.send_to(&ack, from)
            .map_err(|e| HermitixError::Network(format!("发送 ACK 失败: {e}")))?;

        // 校验往返（PIN 路径）或信任令牌往返（快速通道）——同一把 socket 同一 ctx。
        let ctx = SessionContext { session_id, epoch: 1, keys, peer_pubkey: client_pub, protocol_version: negotiated, peer_caps: client_caps };
        let outcome = if fast_path {
            self.trust_round(socket, &ctx)
        } else {
            self.verify_round(socket, &ctx)
        };
        match outcome {
            VerifyOutcome::Ok => {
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
                "等待客户端配对校验超时——网络丢包或对端异常退出".into())),
        }
    }

    /// 信任模式确认往返（快速通道）：收 TRUST_OK（input_key 令牌）→ 解密 →
    /// 回 TRUST_OK_ACK（av_key 令牌）。解不开 = 对端密钥不同：AUTH_FAIL + 拒绝。
    fn trust_round(&self, socket: &UdpSocket, ctx: &SessionContext) -> VerifyOutcome {
        socket.set_read_timeout(Some(Duration::from_millis(VERIFY_TIMEOUT_MS)))
            .map_err(|e| HermitixError::Network(e.to_string())).ok();
        let tctx = verify_ctx(ctx.input_key(), ctx.session_id);
        let mut buf = [0u8; 512];
        // 总等待 ≈ VERIFY_TIMEOUT_MS × (VERIFY_RETRIES + 1)，容忍客户端重发间隔。
        for _ in 0..(VERIFY_RETRIES + 1) {
            match socket.recv_from(&mut buf) {
                Ok((n, from)) if n >= 5 && buf[..4] == FRAME_MAGIC && buf[4] == TRUST_OK_TAG => {
                    let opened = tctx.decrypt_at(&buf[5..n], TRUST_OK_AAD, 0)
                        .map(|p| p == TRUST_OK_PLAINTEXT).unwrap_or(false);
                    if opened {
                        let mut okctx = verify_ctx(ctx.av_key(), ctx.session_id);
                        if let Ok((ct, _)) = okctx.encrypt(TRUST_OK_PLAINTEXT, TRUST_OK_ACK_AAD) {
                            let mut ok = Vec::with_capacity(6 + ct.len());
                            ok.extend_from_slice(&FRAME_MAGIC);
                            ok.push(TRUST_OK_ACK_TAG);
                            ok.extend_from_slice(&ct);
                            let _ = socket.send_to(&ok, from);
                        }
                        return VerifyOutcome::Ok;
                    }
                    let _ = socket.send_to(&[FRAME_MAGIC.as_ref(), &[AUTH_FAIL_TAG]].concat(), from);
                    return VerifyOutcome::Rejected;
                }
                Ok(_) => { /* 其他包（含迟到 VERIFY）：继续等 */ }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut => { /* 继续等 */ }
                Err(_) => return VerifyOutcome::Timeout,
            }
        }
        VerifyOutcome::Timeout
    }

    /// 校验往返实现：收 VERIFY → 解密 → 回 VERIFY_OK / AUTH_FAIL。
    fn verify_round(&self, socket: &UdpSocket, ctx: &SessionContext) -> VerifyOutcome {
        socket.set_read_timeout(Some(Duration::from_millis(VERIFY_TIMEOUT_MS)))
            .map_err(|e| HermitixError::Network(e.to_string())).ok();
        let vctx = verify_ctx(ctx.input_key(), ctx.session_id);
        let mut buf = [0u8; 512];
        // 总等待 ≈ VERIFY_TIMEOUT_MS × (VERIFY_RETRIES + 1)，容忍客户端重发间隔。
        for _ in 0..(VERIFY_RETRIES + 1) {
            match socket.recv_from(&mut buf) {
                Ok((n, from)) if n >= 5 && buf[..4] == FRAME_MAGIC && buf[4] == VERIFY_TAG => {
                    let opened = vctx.decrypt_at(&buf[5..n], VERIFY_AAD, 0)
                        .map(|p| p == VERIFY_PLAINTEXT).unwrap_or(false);
                    if opened {
                        // 用 av_key 封回执（与校验密文不同密钥，双密钥确认）。
                        let mut okctx = verify_ctx(ctx.av_key(), ctx.session_id);
                        if let Ok((ct, _)) = okctx.encrypt(VERIFY_OK_PLAINTEXT, VERIFY_OK_AAD) {
                            let mut ok = Vec::with_capacity(6 + ct.len());
                            ok.extend_from_slice(&FRAME_MAGIC);
                            ok.push(VERIFY_OK_TAG);
                            ok.extend_from_slice(&ct);
                            let _ = socket.send_to(&ok, from);
                        }
                        return VerifyOutcome::Ok;
                    }
                    // 解不开 = 对端密钥不同 = PIN 不一致：明确告知后拒绝。
                    let _ = socket.send_to(&[FRAME_MAGIC.as_ref(), &[AUTH_FAIL_TAG]].concat(), from);
                    return VerifyOutcome::Rejected;
                }
                Ok(_) => { /* 其他包：继续等 */ }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut => { /* 继续等 */ }
                Err(_) => return VerifyOutcome::Timeout,
            }
        }
        VerifyOutcome::Timeout
    }
}

/// 校验往返结果。
enum VerifyOutcome { Ok, Rejected, Timeout }

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use std::time::Duration;

    /// accept() 的完整返回（会话上下文 + 客户端设备名 + 主机声明的设备名）。
    type AcceptResult = Result<(SessionContext, String, String)>;

    fn spawn_host(
        host_pin: &str,
        port: u16,
    ) -> (
        thread::JoinHandle<AcceptResult>,
        std::sync::Arc<UdpSocket>,
    ) {
        let responder = HandshakeResponder::with_pin(host_pin).unwrap();
        let host_socket = std::sync::Arc::new(UdpSocket::bind(format!("127.0.0.1:{port}")).unwrap());
        let sock = host_socket.clone();
        let handle = thread::spawn(move || responder.accept(&sock));
        thread::sleep(Duration::from_millis(30));
        (handle, host_socket)
    }

    fn do_handshake(host_pin: &str, client_pin: &str, port: u16) -> (SessionContext, SessionContext) {
        let (handle, _) = spawn_host(host_pin, port);
        let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let initiator = HandshakeInitiator::with_pin(client_pin).unwrap();
        let client_ctx = initiator.handshake(&client_socket, &format!("127.0.0.1:{port}"), "测试客户端").unwrap();
        (client_ctx, handle.join().unwrap().unwrap().0)
    }

    #[test]
    fn handshake_derives_identical_keys() {
        let (c, h) = do_handshake("", "", 49211);
        assert_eq!(c.session_id, h.session_id);
        assert_eq!(c.av_key(), h.av_key());
        assert_eq!(c.input_key(), h.input_key());
    }

    #[test]
    fn matching_pin_derives_identical_keys() {
        let (c, h) = do_handshake("123456", "123456", 49212);
        assert_eq!(c.av_key(), h.av_key());
        assert_eq!(c.input_key(), h.input_key());
    }

    /// v0.6 版本协商（新↔新）：双端各附版本字节，协商 = min = 当前协议版本。
    #[test]
    fn handshake_negotiates_current_protocol_version() {
        let (c, h) = do_handshake("", "", 49213);
        assert_eq!(c.protocol_version, PROTOCOL_VERSION);
        assert_eq!(h.protocol_version, PROTOCOL_VERSION);
    }

    /// v0.6 HELLO 版本解析：旧客户端（无尾字节 / 仅 flags）= LEGACY；
    /// 新客户端（flags+version）= 所声称版本；声称 0 视为无效。
    #[test]
    fn parse_hello_version_compat() {
        let mut buf = vec![0u8; 60];
        let name_end = 54usize;
        // 旧客户端：恰 1 尾字节 flags（n = name_end+1）
        buf[name_end] = HELLO_FLAG_TRUST_REQ;
        assert_eq!(parse_hello_version(&buf, name_end + 1, name_end), PROTOCOL_VERSION_LEGACY);
        // 旧客户端：无尾字节
        assert_eq!(parse_hello_version(&buf, name_end, name_end), PROTOCOL_VERSION_LEGACY);
        // 新客户端：两尾字节 flags+version
        buf[name_end + 1] = PROTOCOL_VERSION;
        assert_eq!(parse_hello_version(&buf, name_end + 2, name_end), PROTOCOL_VERSION);
        // 声称 0 = 无效按 LEGACY
        buf[name_end + 1] = 0;
        assert_eq!(parse_hello_version(&buf, name_end + 2, name_end), PROTOCOL_VERSION_LEGACY);
    }

    /// v0.6 ACK 版本解析：旧主机（43 字节）= LEGACY；新主机（44 字节）= 所声称版本。
    #[test]
    fn parse_ack_version_compat() {
        let mut buf = vec![0u8; 48];
        assert_eq!(parse_ack_version(&buf, ACK_LEN), PROTOCOL_VERSION_LEGACY);
        assert_eq!(parse_ack_version(&buf, ACK_STATE_LEN), PROTOCOL_VERSION_LEGACY);
        assert_eq!(parse_ack_version(&buf, ACK_FLAGS_LEN), PROTOCOL_VERSION_LEGACY);
        buf[ACK_FLAGS_LEN] = PROTOCOL_VERSION;
        assert_eq!(parse_ack_version(&buf, ACK_VERSION_LEN), PROTOCOL_VERSION);
        buf[ACK_FLAGS_LEN] = 0;
        assert_eq!(parse_ack_version(&buf, ACK_VERSION_LEN), PROTOCOL_VERSION_LEGACY);
    }

    /// v0.7 HELLO 能力字节解析：旧客户端（无尾字节 / 仅 flags / flags+version）
    /// = 0（按 8bit SDR 推流）；新客户端（flags+version+caps）= 所上报位集。
    #[test]
    fn parse_hello_caps_compat() {
        let mut buf = vec![0u8; 60];
        let name_end = 54usize;
        buf[name_end] = 0; // flags
        buf[name_end + 1] = PROTOCOL_VERSION; // version
        // 旧客户端：至多两尾字节（无 caps）。
        assert_eq!(parse_hello_caps(&buf, name_end + 1, name_end), 0);
        assert_eq!(parse_hello_caps(&buf, name_end + 2, name_end), 0);
        assert_eq!(parse_hello_caps(&buf, name_end, name_end), 0);
        // 新客户端：三尾字节 flags+version+caps。
        buf[name_end + 2] = HELLO_CAP_FLAG_HEVC;
        assert_eq!(parse_hello_caps(&buf, name_end + 3, name_end), HELLO_CAP_FLAG_HEVC);
        // 未置位的 caps 字节 = 0（显式声明无 HEVC 能力）。
        buf[name_end + 2] = 0;
        assert_eq!(parse_hello_caps(&buf, name_end + 3, name_end), 0);
    }

    /// v0.7 握手 e2e：客户端上报 HEVC 能力位，主机侧 ctx 完整收到；
    /// 未上报（默认 0）时主机侧为 0（发送门按 8bit SDR）。
    #[test]
    fn handshake_carries_client_caps_to_host() {
        let port = 49231;
        let (handle, _) = spawn_host("", port);
        let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let initiator = HandshakeInitiator::with_pin("")
            .unwrap()
            .with_client_caps(HELLO_CAP_FLAG_HEVC);
        let ctx = initiator
            .handshake(&client_socket, &format!("127.0.0.1:{port}"), "HDR 客户端")
            .expect("握手应成功");
        // 客户端视角：对端是主机，主机不上报能力位（恒 0）。
        assert!(!ctx.peer_supports_hevc(), "客户端 ctx 的对端（主机）无能力位");
        let (host_ctx, _, _) = handle.join().unwrap().expect("主机侧握手应成功");
        assert!(host_ctx.peer_supports_hevc(), "主机 ctx 应带客户端 HEVC 能力位");

        // 不上报能力（v0.6 语义兼容）：主机侧 ctx 为 0。
        let port2 = 49232;
        let (handle2, _) = spawn_host("", port2);
        let socket2 = UdpSocket::bind("127.0.0.1:0").unwrap();
        let plain = HandshakeInitiator::with_pin("").unwrap();
        let ctx2 = plain
            .handshake(&socket2, &format!("127.0.0.1:{port2}"), "SDR 客户端")
            .expect("握手应成功");
        assert!(!ctx2.peer_supports_hevc());
        let (host_ctx2, _, _) = handle2.join().unwrap().expect("主机侧握手应成功");
        assert!(!host_ctx2.peer_supports_hevc(), "未上报能力时主机侧必须为 0");
    }

    // 注：原 wrong_pin_derives_different_keys（仅比较密钥不同）已被
    // wrong_pin_fails_handshake_with_pin_mismatch 取代——错误 PIN 现在在
    // 握手期即被校验往返拒绝，不再产生「密钥不同但握手成功」的半可用会话。

    #[test]
    fn wrong_pin_fails_handshake_with_pin_mismatch() {
        // 评审 B-1：错误 PIN 必须在握手期即失败，而不是等首帧 AEAD 失败。
        let (handle, _) = spawn_host("123456", 49214);
        let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let initiator = HandshakeInitiator::with_pin("654321").unwrap();
        let err = initiator.handshake(&client_socket, "127.0.0.1:49214", "坏 PIN 客户端").err().expect("错误 PIN 必须握手失败");
        assert!(matches!(err, HermitixError::PinMismatch), "实际错误: {err}");
        let host_err = handle.join().unwrap().err().expect("主机侧也必须拒绝");
        assert!(matches!(host_err, HermitixError::PinMismatch), "主机侧也应拒绝: {host_err}");
    }

    #[test]
    fn client_name_passes_through() {
        let (handle, _) = spawn_host("", 49215);
        let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let initiator = HandshakeInitiator::new().unwrap();
        let _ = initiator.handshake(&client_socket, "127.0.0.1:49215", "书房-笔记本").unwrap();
        let (_, _, name) = handle.join().unwrap().unwrap();
        assert_eq!(name, "书房-笔记本");
    }

    #[test]
    fn long_name_truncated_on_utf8_boundary() {
        let (handle, _) = spawn_host("", 49216);
        let long = "很长的设备名字符串".repeat(12); // 远超 48 字节
        let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let initiator = HandshakeInitiator::new().unwrap();
        let _ = initiator.handshake(&client_socket, "127.0.0.1:49216", &long).unwrap();
        let (_, _, name) = handle.join().unwrap().unwrap();
        assert!(!name.is_empty());
        assert!(name.len() <= NAME_MAX);
        // 边界安全：能完整 decode
        let _ = String::from_utf8(name.clone().into_bytes()).unwrap();
    }

    #[test]
    fn invalid_pin_rejected() {
        assert!(HandshakeInitiator::with_pin("12345").is_err());
        assert!(HandshakeResponder::with_pin("abcdef").is_err());
    }

    /// M4-A 状态字节编解码：三值往返一致；约定外字节一律 Unknown
    /// （宁可多引导，不把探测失败/恶意字节误报成"可用"）。
    #[test]
    fn host_session_state_byte_roundtrip() {
        for s in [
            HostSessionState::Available,
            HostSessionState::RdpRemote,
            HostSessionState::SecureDesktop,
            HostSessionState::Unknown,
        ] {
            assert_eq!(HostSessionState::from_byte(s.to_byte()), s, "字节 {:02x}", s.to_byte());
        }
        for junk in [0x04u8, 0x7f, 0xff] {
            assert_eq!(HostSessionState::from_byte(junk), HostSessionState::Unknown, "垃圾字节 {junk:#04x}");
        }
        assert!(!HostSessionState::Available.needs_guidance());
        assert!(HostSessionState::RdpRemote.needs_guidance());
        assert!(HostSessionState::SecureDesktop.needs_guidance());
        assert!(HostSessionState::Unknown.needs_guidance());
        for s in [HostSessionState::Available, HostSessionState::RdpRemote, HostSessionState::SecureDesktop, HostSessionState::Unknown] {
            assert!(!s.reason().is_empty(), "{s:?} 缺引导原因文案");
        }
    }

    /// M4-A ACK 解析：旧主机 41 字节 ACK（无尾字节）= Available（旧行为不回归）；
    /// 42 字节 = 读尾部状态字节。
    #[test]
    fn ack_state_parsing_prefers_legacy_compat() {
        // 旧格式 ACK：magic + tag + host_pub + session，正好 ACK_LEN。
        let mut legacy = vec![0u8; ACK_LEN];
        legacy[..4].copy_from_slice(&FRAME_MAGIC);
        legacy[4] = ACK_TAG;
        assert_eq!(parse_ack_state(&legacy, legacy.len()), HostSessionState::Available);
        // 41 字节但尾部是垃圾（不应被读作状态——长度不够）。
        assert_eq!(parse_ack_state(&legacy, ACK_LEN - 1), HostSessionState::Available);
        // 新格式：尾部 0x01（RdpRemote）。
        let mut extended = legacy.clone();
        extended.push(0x01);
        assert_eq!(parse_ack_state(&extended, extended.len()), HostSessionState::RdpRemote);
        // 新格式尾部未知字节 → Unknown（保守引导）。
        extended[ACK_LEN] = 0x09;
        assert_eq!(parse_ack_state(&extended, extended.len()), HostSessionState::Unknown);
    }

    /// M4-A 端到端：探针回报的状态经 ACK 尾字节完整送达客户端；
    /// 未配置探针 = Available（bench/e2e 宿主不弹引导卡片）。
    #[test]
    fn host_state_reaches_client_via_ack_tail() {
        // 主机探针回报 RdpRemote。
        let responder = HandshakeResponder::new()
            .unwrap()
            .with_state_probe(|| HostSessionState::RdpRemote);
        let host_socket = std::sync::Arc::new(UdpSocket::bind("127.0.0.1:49217").unwrap());
        let sock = host_socket.clone();
        let handle = thread::spawn(move || responder.accept(&sock));
        thread::sleep(Duration::from_millis(30));
        let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let initiator = HandshakeInitiator::new().unwrap();
        let (_, state) = initiator
            .handshake_with_state(&client_socket, "127.0.0.1:49217", "引导测试客户端")
            .unwrap();
        assert_eq!(state, HostSessionState::RdpRemote, "客户端应收到主机回报的 RDP 状态");
        handle.join().unwrap().unwrap();

        // 未配置探针：客户端收到的状态 = Available（不误弹引导）。
        let (handle2, _) = spawn_host("", 49218);
        let client2 = UdpSocket::bind("127.0.0.1:0").unwrap();
        let init2 = HandshakeInitiator::new().unwrap();
        let (_, state2) = init2
            .handshake_with_state(&client2, "127.0.0.1:49218", "无探针客户端")
            .unwrap();
        assert_eq!(state2, HostSessionState::Available);
        handle2.join().unwrap().unwrap();
    }

    /// v0.8 输入能力位 ACK 解析（组合工具条预提示）：41/42/43/44 字节
    /// （旧主机/无 caps）= 0（无预置不支持，全部可发）；45 字节才读尾位。
    #[test]
    fn ack_input_caps_parsing_prefers_legacy_compat() {
        // 旧格式 ACK：magic + tag + host_pub + session，正好 ACK_LEN。
        let mut legacy = vec![0u8; ACK_LEN];
        legacy[..4].copy_from_slice(&FRAME_MAGIC);
        legacy[4] = ACK_TAG;
        // 41/42/43/44 字节（state/flags/version 各补一位后仍无 input caps）：
        // 一律 0——旧主机对组合工具条没有预置不支持，客户端全部可发。
        for n in [
            ACK_LEN,
            ACK_STATE_LEN,
            ACK_FLAGS_LEN,
            ACK_VERSION_LEN,
        ] {
            assert_eq!(parse_ack_input_caps(&legacy, n), 0, "长度 {n} 不应读出能力位");
        }
        // 45 字节完整新格式：state/flags/version 补齐后附能力位。
        let mut extended = legacy.clone();
        extended.push(HostSessionState::Available.to_byte());
        extended.push(0);
        extended.push(PROTOCOL_VERSION);
        extended.push(ACK_INPUT_CAP_FLAG_NO_WIN);
        assert_eq!(
            parse_ack_input_caps(&extended, extended.len()),
            ACK_INPUT_CAP_FLAG_NO_WIN,
            "45 字节应读出主机输入能力位"
        );
        // 45 字节但尾部位 0 = 无预置不支持。
        extended[ACK_VERSION_LEN] = 0;
        assert_eq!(parse_ack_input_caps(&extended, extended.len()), 0);
    }

    /// v0.8 输入能力位端到端：主机探针回报 NO_WIN → 客户端
    /// `HandshakeOutcome.host_input_caps` 如实收到；未配置探针 = 0
    /// （bench/e2e 宿主无预置禁用，组合工具条按钮全部可点）。
    #[test]
    fn host_input_caps_reach_client_via_ack_tail() {
        let responder = HandshakeResponder::new()
            .unwrap()
            .with_input_caps_probe(|| ACK_INPUT_CAP_FLAG_NO_WIN);
        let host_socket = std::sync::Arc::new(UdpSocket::bind("127.0.0.1:49239").unwrap());
        let sock = host_socket.clone();
        let handle = thread::spawn(move || responder.accept(&sock));
        thread::sleep(Duration::from_millis(30));
        let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let initiator = HandshakeInitiator::new().unwrap();
        let outcome = initiator
            .handshake_full(&client_socket, "127.0.0.1:49239", "能力位客户端")
            .unwrap();
        assert_eq!(
            outcome.host_input_caps, ACK_INPUT_CAP_FLAG_NO_WIN,
            "客户端应收到主机回报的输入能力位（Win 不可注入）"
        );
        handle.join().unwrap().unwrap();

        // 未配置探针：客户端收到 0（无预置禁用）。
        let (handle2, _) = spawn_host("", 49240);
        let client2 = UdpSocket::bind("127.0.0.1:0").unwrap();
        let init2 = HandshakeInitiator::new().unwrap();
        let outcome2 = init2
            .handshake_full(&client2, "127.0.0.1:49240", "无探针客户端")
            .unwrap();
        assert_eq!(outcome2.host_input_caps, 0);
        handle2.join().unwrap().unwrap();
    }

    // ---- v0.4.3 互信机制（信任模式快速通道）----

    /// 信任门：全部放行（单测替身，等价于「信任库命中 Mutual」）。
    fn gate_all(_pubkey: &[u8; 32]) -> bool { true }
    /// 信任门：全部拒绝（等价于「未互信/已撤销」）。
    fn gate_none(_pubkey: &[u8; 32]) -> bool { false }

    /// 快速通道端到端：主机侧配信任门，客户端请求免验——**双方 PIN 完全不同
    /// 也能建会话**（证明全程未接触配对码）；ACK 确认位置位、fast_path=true。
    #[test]
    fn trust_fast_path_establishes_without_pin() {
        let responder = HandshakeResponder::with_pin("999999")
            .unwrap()
            .with_trust_gate(gate_all);
        let host_socket = std::sync::Arc::new(UdpSocket::bind("127.0.0.1:49221").unwrap());
        let sock = host_socket.clone();
        let handle = thread::spawn(move || responder.accept(&sock));
        thread::sleep(Duration::from_millis(30));

        let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        // 客户端 PIN 为空——若错误地走了 PIN 路径，密钥必然不一致、握手必败。
        let initiator = HandshakeInitiator::with_identity(DeviceIdentity::ephemeral(), "")
            .unwrap()
            .with_trust_fast(true);
        let outcome = initiator
            .handshake_full(&client_socket, "127.0.0.1:49221", "互信客户端")
            .unwrap();
        assert!(outcome.fast_path, "主机确认了快速通道");
        let host_ctx = handle.join().unwrap().unwrap().0;
        assert_eq!(outcome.ctx.session_id, host_ctx.session_id);
        assert_eq!(outcome.ctx.av_key(), host_ctx.av_key(), "同路径派生密钥一致");
        assert_eq!(outcome.ctx.input_key(), host_ctx.input_key());
    }

    /// 未互信回落：信任门拒绝 → 主机不置确认位 → 客户端自动回落 PIN + VERIFY，
    /// 两端 PIN 一致时照常建会话（互连矩阵「新客户端（已互信标记但主机未认）」行）。
    #[test]
    fn trust_fast_denied_falls_back_to_pin_path() {
        let responder = HandshakeResponder::with_pin("123456")
            .unwrap()
            .with_trust_gate(gate_none);
        let host_socket = std::sync::Arc::new(UdpSocket::bind("127.0.0.1:49222").unwrap());
        let sock = host_socket.clone();
        let handle = thread::spawn(move || responder.accept(&sock));
        thread::sleep(Duration::from_millis(30));

        let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let initiator = HandshakeInitiator::with_pin("123456")
            .unwrap()
            .with_trust_fast(true); // 请求了，但主机不认
        let outcome = initiator
            .handshake_full(&client_socket, "127.0.0.1:49222", "回落客户端")
            .unwrap();
        assert!(!outcome.fast_path, "主机未确认 → 必须回落 PIN 路径");
        let host_ctx = handle.join().unwrap().unwrap().0;
        assert_eq!(outcome.ctx.av_key(), host_ctx.av_key(), "PIN 路径密钥一致");
    }

    /// 旧主机兼容：responder 未配信任门时，客户端的请求标志被忽略，
    /// 按 PIN 路径完整握手（尾字节被旧主机安全忽略的对称面）。
    #[test]
    fn trust_req_is_ignored_without_gate() {
        let (handle, _) = spawn_host("246813", 49223);
        let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let initiator = HandshakeInitiator::with_pin("246813")
            .unwrap()
            .with_trust_fast(true);
        let outcome = initiator
            .handshake_full(&client_socket, "127.0.0.1:49223", "旧主机客户端")
            .unwrap();
        assert!(!outcome.fast_path);
        handle.join().unwrap().unwrap();
    }

    /// 伪造信任令牌：对端声称走快速通道（HELLO 置 REQ，主机确认了 ACK 标志），
    /// 却用 PIN 路径密钥发 VERIFY——主机等的是 TRUST_OK 令牌，解不开即超时拒绝，
    /// **不建立会话**（§6.2-2 伪造标志无意义 + 验收标准 5）。
    #[test]
    fn forged_trust_token_is_rejected() {
        let responder = HandshakeResponder::with_pin("111111")
            .unwrap()
            .with_trust_gate(gate_all);
        let host_socket = std::sync::Arc::new(UdpSocket::bind("127.0.0.1:49224").unwrap());
        let sock = host_socket.clone();
        let handle = thread::spawn(move || responder.accept(&sock));
        thread::sleep(Duration::from_millis(30));

        // 手工构造 HELLO（置 REQ 标志）——绕过任何高层 API，模拟恶意客户端。
        let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let id = DeviceIdentity::ephemeral();
        let salt = hermitix_crypto::random_salt().unwrap();
        let name = b"Forger";
        let mut hello = Vec::with_capacity(HELLO_NAMED_MIN + name.len() + 1);
        hello.extend_from_slice(&FRAME_MAGIC);
        hello.push(HELLO_TAG);
        hello.extend_from_slice(&id.public_bytes());
        hello.extend_from_slice(&salt);
        hello.push(name.len() as u8);
        hello.extend_from_slice(name);
        hello.push(HELLO_FLAG_TRUST_REQ);
        client_socket.send_to(&hello, "127.0.0.1:49224").unwrap();

        // 读 ACK：主机确认了快速通道（否则本用例不成立）。
        client_socket
            .set_read_timeout(Some(Duration::from_millis(HANDSHAKE_TIMEOUT_MS)))
            .unwrap();
        let mut buf = [0u8; 256];
        let (n, _) = client_socket.recv_from(&mut buf).unwrap();
        assert_eq!(parse_ack_flags(&buf, n) & ACK_FLAG_TRUST_ACK, ACK_FLAG_TRUST_ACK, "主机应确认快速通道");

        // 伪造者用 PIN 路径密钥（111111）封一个 VERIFY 帧发出去——主机在信任
        // 分支只认 TRUST_OK，VERIFY 包被无视 → 超时拒绝。
        let shared = id.diffie_hellman({
            let mut host_pub = [0u8; 32];
            host_pub.copy_from_slice(&buf[5..37]);
            host_pub
        });
        let keys = derive_session_keys(&pin_salt(&salt, "111111"), &shared).unwrap();
        let mut session_id = [0u8; 4];
        session_id.copy_from_slice(&salt[0..4]);
        let mut vctx = verify_ctx(keys.input, session_id);
        let (ct, _) = vctx.encrypt(VERIFY_PLAINTEXT, VERIFY_AAD).unwrap();
        let mut verify = Vec::with_capacity(6 + ct.len());
        verify.extend_from_slice(&FRAME_MAGIC);
        verify.push(VERIFY_TAG);
        verify.extend_from_slice(&ct);
        client_socket.send_to(&verify, "127.0.0.1:49224").unwrap();

        let host_result = handle.join().unwrap();
        // 不碰 Ok 值：SessionContext 含密钥材料，按设计不派生 Debug。
        let err = match host_result {
            Ok(_) => panic!("伪造令牌不得建立会话"),
            Err(e) => e,
        };
        let msg = err.to_string();
        assert!(msg.contains("超时"), "应因等不到合法 TRUST_OK 而超时: {msg}");
    }

    /// ACK flags 解析：41/42 字节（旧主机/无 flags）= 0；43 字节读标志位。
    #[test]
    fn ack_flags_parsing_prefers_legacy_compat() {
        let mut legacy = vec![0u8; ACK_STATE_LEN];
        legacy[..4].copy_from_slice(&FRAME_MAGIC);
        legacy[4] = ACK_TAG;
        assert_eq!(parse_ack_flags(&legacy, legacy.len()), 0, "42 字节 ACK（无 flags）= 0");
        assert_eq!(parse_ack_flags(&legacy, ACK_LEN), 0, "41 字节旧 ACK = 0");
        let mut extended = legacy.clone();
        extended.push(ACK_FLAG_TRUST_ACK);
        assert_eq!(parse_ack_flags(&extended, extended.len()), ACK_FLAG_TRUST_ACK);
        extended[ACK_STATE_LEN] = 0x02; // 约定外位：仅 bit0 有意义
        assert_eq!(parse_ack_flags(&extended, extended.len()) & ACK_FLAG_TRUST_ACK, 0);
    }
}
