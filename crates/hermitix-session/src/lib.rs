//! 会话握手：X25519 密钥交换 + PIN 知识因子 + 会话密钥建立 + 配对校验往返。
//!
//! 包格式（UDP，前 4 字节均为 FRAME_MAGIC="HXP1"）：
//! - HELLO     : tag=H | client_pub[32] | salt[16] | name_len[1] | name[name_len]
//!   [| flags[1] [| version[1] [| media_caps[1] [| cipher_caps[1]]]]];
//!   （name_len=0 或总长=53 的旧格式 = 无设备名，兼容解析；
//! - HELLO_ACK : tag=R | host_pub[32]   | session[4] [| state[1] [| flags[1]]]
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
//! 主机按信任库（fp(client_pub) 命中 Mutual）决定是否置 TRUST_OK 快速通道——
//! 双方以 `hxp-v1t/*` 标签派生会话钥（不含 PIN），一次 TRUST_OK 令牌往返确认，
//! **全程不接触配对码**；主机不置确认位则客户端自动回落 PIN + VERIFY（§9.1 互连矩阵）。

pub mod identity;
pub mod identity_store;
pub mod packet_source;
pub mod permissions;
pub mod trust;

pub use identity::DeviceIdentity;
pub use packet_source::{PacketSource, UdpSource};
pub use permissions::{PermissionBits, DEFAULT_PERMISSIONS};
pub use trust::{TrustCheck, TrustLevel, TrustStore, TrustedDevice};

/// （trust.rs 持久化往返 / identity.rs 身份落盘）共用此锁串行——环境变量
#[cfg(test)]
pub(crate) static TEST_DATA_DIR_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

use hermitix_core::{
    negotiate_version, pack_hdr_request, unpack_hdr_request, HdrMode, HermitixError, Result,
    FRAME_MAGIC, PROTOCOL_VERSION, PROTOCOL_VERSION_LEGACY,
};
use hermitix_crypto::{derive_session_keys, derive_session_keys_trusted, random_salt, SessionKeys};
use hermitix_crypto::{AeadContext, CipherKind};
use sha2::{Digest, Sha256};
use std::net::UdpSocket;
use std::sync::Arc;
use std::time::Duration;

const HELLO_TAG: u8 = b'H';
const ACK_TAG: u8 = b'R';
const VERIFY_TAG: u8 = b'V';
const VERIFY_OK_TAG: u8 = b'K';
/// 信任模式（快速通道）确认帧：替代 VERIFY 的一次 AEAD 令牌往返。
const TRUST_OK_TAG: u8 = b'T';
const TRUST_OK_ACK_TAG: u8 = b'A';
const AUTH_FAIL_TAG: u8 = b'F';
/// PIN 限速锁定帧（tag=L）：主机告知客户端「本来源已被限速锁定」。
/// 尾字节 = 剩余锁定秒数（u8，封顶 255）。旧客户端不认识该 tag →
/// 当作未知包忽略，最终表现为等待校验超时（行为不变，只是信息更少）。
const PIN_LOCKED_TAG: u8 = b'L';
/// 载荷 = 错误码 u16（小端），如 0x9002 = DeviceRevoked（协议 §9 撤销墓碑）。
/// 旧客户端不认识该 tag → 当未知包忽略（行为退化为等超时，不更坏）；
/// 新客户端据此把「已被撤销」如实呈现给用户，而不是只看到一个超时。
const REJECT_TAG: u8 = b'X';
/// 主机批准挂起帧（tag=W，阶段2a）：陌生设备已进待批准清单、主机窗口内等待裁决。
/// 尾 2 字节 = 批准等待窗口（u16 秒，小端）。客户端收到此帧后按窗口延长等待
/// 继续帧（ACK 或最终 REJECT）；旧客户端不认识该 tag → 按非法握手响应处理
/// （挂起流程是新主机配置，旧客户端不会连到批准模式主机）。
const APPROVAL_HOLD_TAG: u8 = b'W';
/// 旧格式 HELLO 长度（无设备名）。
const HELLO_LEN: usize = 4 + 1 + 32 + 16;
/// 含 name_len 字节的最小 HELLO 长度。
const HELLO_NAMED_MIN: usize = HELLO_LEN + 1;
const ACK_LEN: usize = 4 + 1 + 32 + 4;
const ACK_STATE_LEN: usize = ACK_LEN + 1;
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
/// HELLO **媒体能力**字节 bit0（v0.7，R1 HDR）：客户端支持 HEVC Main10 解码 +
/// HDR 呈现链。旧客户端无该尾字节 = 0（主机按 8bit SDR 链推流——发送门）。
///
/// [`HELLO_CIPHER_CAP_BIT_CHACHA`]。二者曾复用 bit0，导致「HEVC 能力」被误判为
/// 「支持 AES」，进而让强制 ChaCha 的客户端被主机静默改选 AES。
pub const HELLO_CAP_FLAG_HEVC: u8 = 0x01;
/// HELLO 媒体字节里**能力位**的掩码（当前只有 bit0 = HEVC）。
///
/// bit1-2 归属客户端 HDR 请求（`hermitix_core::pack_hdr_request`），
pub const HELLO_CAP_MASK: u8 = 0x01;
pub const HELLO_CIPHER_CAP_BIT_AES: u8 = CipherKind::BIT_AES;
pub const HELLO_CIPHER_CAP_BIT_CHACHA: u8 = CipherKind::BIT_CHACHA;
/// 给出明确错误，而不是等 ACK 超时后得到含糊的网络错误。
const CIPHER_FAIL_TAG: u8 = b'C';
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
        while cut > 0 && (bytes[cut] & 0xC0) == 0x80 {
            cut -= 1;
        } // 不切 UTF-8 多字节
        bytes.truncate(cut);
    }
    bytes
}

/// 两端若已约定 ChaCha，这里也必须用 ChaCha，否则 TRUST_OK 校验必然失败。
fn verify_ctx(key: [u8; 32], session_id: [u8; 4], cipher: CipherKind) -> AeadContext {
    AeadContext::new(cipher, key, session_id)
}

///
/// # 规则
///
/// 1. 本端强制某算法且对端支持 → 用强制的那个
/// 2. 本端强制但对端不支持 → **返回 None（拒绝连接）**，不降级
/// 3. 本端 Auto → 取双方共同支持里偏好的（AES 优先：有硬件加速，更快）
/// 4. 无交集 → 返回 None
///
///
/// 加密是安全边界。协商失败必须显式失败，让用户看到「对端不支持该算法」，
/// 而不是悄悄改成不加密——那会把键鼠输入暴露给同网段。
///
/// # 参数
/// - `local_choice`：本端配置的算法策略
/// - `peer_bitmap`：对端 HELLO 能力位（bit0 AES / bit1 ChaCha；0 = 旧端只支持 AES）
pub fn negotiate_cipher_kind(
    local_choice: hermitix_core::CipherChoice,
    peer_bitmap: u8,
) -> Option<CipherKind> {
    const AES_BIT: u8 = CipherKind::BIT_AES;
    let peer = if peer_bitmap == 0 {
        AES_BIT
    } else {
        peer_bitmap
    };
    negotiate_cipher_from_bitmap(local_choice, peer)
}

/// 按**明确存在**的加密能力字节协商。
///
fn negotiate_cipher_from_offer(
    local_choice: hermitix_core::CipherChoice,
    peer_offer: Option<u8>,
) -> Option<CipherKind> {
    match peer_offer {
        None => negotiate_cipher_from_bitmap(local_choice, CipherKind::BIT_AES),
        Some(0) => None,
        Some(bitmap) => negotiate_cipher_from_bitmap(local_choice, bitmap),
    }
}

///
/// 这一步防止旧主机忽略新客户端的独立能力字节后静默改选别的算法。
fn selected_cipher_is_offered(offer: Option<u8>, selected: CipherKind) -> bool {
    let allowed = offer.unwrap_or(CipherKind::BIT_AES);
    allowed & selected.bit() != 0
}

fn negotiate_cipher_from_bitmap(
    local_choice: hermitix_core::CipherChoice,
    peer_bitmap: u8,
) -> Option<CipherKind> {
    const AES_BIT: u8 = CipherKind::BIT_AES;
    let local_bit = choice_to_cipher_bitmap(local_choice);
    let common = local_bit & peer_bitmap;
    if common == 0 {
        return None;
    }
    // 共同支持里优先 AES（硬件加速路径，吞吐与延迟都更好）。
    if common & AES_BIT != 0 {
        Some(CipherKind::Aes256Gcm)
    } else {
        Some(CipherKind::ChaCha20Poly1305)
    }
}

/// 本端算法策略 → 能力位图。
///
/// `Auto` = 两种都支持（由对端与硬件决定实际用哪个）；强制档只报那一位。
fn choice_to_cipher_bitmap(choice: hermitix_core::CipherChoice) -> u8 {
    match choice {
        hermitix_core::CipherChoice::Auto => CipherKind::BIT_AES | CipherKind::BIT_CHACHA,
        hermitix_core::CipherChoice::Aes256Gcm => CipherKind::BIT_AES,
        hermitix_core::CipherChoice::ChaCha20Poly1305 => CipherKind::BIT_CHACHA,
    }
}
/// 构造 PIN 限速锁定帧：`FRAME_MAGIC | 'L' | 剩余秒数(u8)`。
///
/// 旧客户端不认识该 tag → 当未知包忽略（行为退化为等超时，不更糟）。
fn pin_locked_frame(retry_after_secs: u32) -> Vec<u8> {
    let mut frame = Vec::with_capacity(6);
    frame.extend_from_slice(&FRAME_MAGIC);
    frame.push(PIN_LOCKED_TAG);
    frame.push(retry_after_secs.min(255) as u8);
    frame
}

/// 解析 PIN 限速锁定帧 → 剩余锁定秒数；不是该帧则 None。
fn parse_pin_locked_frame(buf: &[u8], n: usize) -> Option<u32> {
    if n >= 6 && buf[..4] == FRAME_MAGIC && buf[4] == PIN_LOCKED_TAG {
        Some(buf[5] as u32)
    } else {
        None
    }
}

fn reject_frame(code: u16) -> Vec<u8> {
    let mut frame = Vec::with_capacity(7);
    frame.extend_from_slice(&FRAME_MAGIC);
    frame.push(REJECT_TAG);
    frame.extend_from_slice(&code.to_le_bytes());
    frame
}

/// REJECT 帧 detail 字节（第 8 字节）：在同一 REJECT 帧内区分「待批准」与「已拒绝」。
/// 旧 7 字节帧不带此字节；旧客户端只读前 7 字节，第 8 字节被安全忽略。
pub const REJECT_DETAIL_APPROVAL_PENDING: u8 = 0x01;
pub const REJECT_DETAIL_HOST_REJECTED: u8 = 0x02;

/// REJECT detail：批准等待超时——主机在挂起窗口内未收到裁决（阶段2a）。
/// 客户端消息含「待主机批准」：twin 客户端的退避重试仍视其为可重试。
pub const REJECT_DETAIL_APPROVAL_TIMEOUT: u8 = 0x03;

/// 带 detail 字节的 REJECT 帧（8 字节）：code + detail。见 [`REJECT_DETAIL_APPROVAL_PENDING`]。
fn reject_frame_with_detail(code: u16, detail: u8) -> Vec<u8> {
    let mut frame = Vec::with_capacity(8);
    frame.extend_from_slice(&FRAME_MAGIC);
    frame.push(REJECT_TAG);
    frame.extend_from_slice(&code.to_le_bytes());
    frame.push(detail);
    frame
}

/// 解析主机拒绝帧 → 稳定错误码；不是该帧则 None。
fn parse_reject_frame(buf: &[u8], n: usize) -> Option<u16> {
    if n >= 7 && buf[..4] == FRAME_MAGIC && buf[4] == REJECT_TAG {
        Some(u16::from_le_bytes([buf[5], buf[6]]))
    } else {
        None
    }
}

/// 解析 REJECT 帧的 detail 字节（第 8 字节）；旧 7 字节帧（不带 detail）或非拒绝帧 → None。
/// 见 [`REJECT_DETAIL_APPROVAL_PENDING`] / [`REJECT_DETAIL_HOST_REJECTED`]。
fn parse_reject_detail(buf: &[u8], n: usize) -> Option<u8> {
    if n >= 8 && buf[..4] == FRAME_MAGIC && buf[4] == REJECT_TAG {
        Some(buf[7])
    } else {
        None
    }
}

/// 客户端收到 HOLD 帧后的等待余量（秒）：覆盖窗口结束后的 ACK/最终 REJECT 往返。
const HOLD_CLIENT_MARGIN_SECS: u64 = 10;

/// 构造主机批准挂起帧：`FRAME_MAGIC | 'W' | 窗口秒数(u16 LE)`。
fn approval_hold_frame(wait_secs: u64) -> Vec<u8> {
    let mut frame = Vec::with_capacity(7);
    frame.extend_from_slice(&FRAME_MAGIC);
    frame.push(APPROVAL_HOLD_TAG);
    frame.extend_from_slice(&(wait_secs.min(u64::from(u16::MAX)) as u16).to_le_bytes());
    frame
}

/// 解析主机批准挂起帧 → 批准等待窗口（秒）；不是该帧则 None。
fn parse_approval_hold_frame(buf: &[u8], n: usize) -> Option<u64> {
    if n >= 7 && buf[..4] == FRAME_MAGIC && buf[4] == APPROVAL_HOLD_TAG {
        Some(u64::from(u16::from_le_bytes([buf[5], buf[6]])))
    } else {
        None
    }
}

///
/// 0x9002（DeviceRevoked）→ `TrustRevoked`（SEC 域，指向「重新配对/联系主机」）；
/// 其余码 → 协议错误并原样带上码（不猜语义）。
fn reject_to_error(code: u16) -> HermitixError {
    if code == hermitix_core::error_codes::DEVICE_REVOKED {
        HermitixError::TrustRevoked("主机已撤销本设备（协议 §9 撤销墓碑）".into())
    } else {
        HermitixError::Protocol(format!("主机拒绝连接（0x{code:04X}）"))
    }
}

/// 按 code + detail 映射拒绝错误：detail 区分「待批准」（客户端可退避重试）与「已拒绝」
/// （不再重试）；无 detail（旧 7 字节帧）→ 回落 [`reject_to_error`]（行为不变）。
/// 不新增错误码——沿用 Protocol 消息约定，与主机侧 accept 循环的错误臂匹配口径一致。
fn reject_to_error_with_detail(code: u16, detail: Option<u8>) -> HermitixError {
    match detail {
        Some(REJECT_DETAIL_APPROVAL_PENDING) => {
            HermitixError::Protocol("待主机批准（等待主机在设备上确认此设备）".into())
        }
        Some(REJECT_DETAIL_HOST_REJECTED) => {
            HermitixError::Protocol("主机已拒绝此设备（主机不再提示）".into())
        }
        Some(REJECT_DETAIL_APPROVAL_TIMEOUT) => {
            HermitixError::Protocol("待主机批准超时（主机未在时限内确认此设备）".into())
        }
        _ => reject_to_error(code),
    }
}

const ACK_CIPHER_LEN: usize = ACK_INPUT_LEN + 1;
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
    /// 对端**媒体能力**位（v0.7，R1 HDR）：bit0 = HEVC Main10 解码能力
    /// （[`HELLO_CAP_FLAG_HEVC`]）。主机侧 = HELLO 媒体能力字节（缺失 = 0，
    /// 旧客户端按 8bit SDR 推流）；客户端侧恒 0（主机不消费该语义）。
    pub peer_caps: u8,
    ///
    /// **双方必须一致**，否则解密必然失败。默认 `Aes256Gcm`：
    /// 不破坏兼容。绝不在无交集时静默回落明文。
    pub cipher: CipherKind,
}

impl SessionContext {
    pub fn av_key(&self) -> [u8; 32] {
        self.keys.av
    }
    pub fn input_key(&self) -> [u8; 32] {
        self.keys.input
    }
    /// 对端是否支持 HEVC Main10 解码（R1 HDR 发送门的必要条件之一）。
    pub fn peer_supports_hevc(&self) -> bool {
        self.peer_caps & HELLO_CAP_FLAG_HEVC != 0
    }

    /// 对端（客户端）请求的 HDR 模式（R5）。
    ///
    /// 主机侧 `peer_caps` = 客户端 HELLO 媒体字节，故可解出请求位；
    /// `None` = 线上请求位是保留值/无法识别——调用方必须显式兜底，
    /// **不得静默当成 Auto**（否则会向不认识 HDR 语义的端强发 HDR）。
    /// 客户端侧 `peer_caps` 恒 0（主机不下发媒体能力），本方法无实际意义。
    pub fn peer_hdr_request(&self) -> Option<HdrMode> {
        unpack_hdr_request(self.peer_caps)
    }

    /// 本会话实际使用的加密算法（R5）：所有 AEAD 通道构造都必须用它，
    /// 不得再硬编码 `CipherKind::Aes256Gcm`。
    pub fn cipher_kind(&self) -> CipherKind {
        self.cipher
    }
}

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
            HostSessionState::RdpRemote => {
                "主机正处于 RDP 远程会话——若对端远控窗口被最小化，主机桌面将被冻结（画面停更）"
            }
            HostSessionState::SecureDesktop => {
                "主机已锁屏或显示安全桌面（UAC/登录界面）——桌面不输出真实内容"
            }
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
        if claimed == 0 {
            PROTOCOL_VERSION_LEGACY
        } else {
            claimed
        }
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

///
/// 收到未知位同样回落 AES——绝不因为认不出就拒绝连接（那会让新客户端
/// 连不上旧主机，属兼容性事故）。
fn parse_ack_cipher(buf: &[u8], n: usize) -> CipherKind {
    if n < ACK_CIPHER_LEN {
        return CipherKind::Aes256Gcm;
    }
    let raw = buf[ACK_INPUT_LEN];
    CipherKind::from_bit(raw).unwrap_or(CipherKind::Aes256Gcm)
}

/// 从 HELLO 帧解析可选尾部协议版本字节（v0.6）：flags 位次之后的第 2 个尾字节。
/// `n <= name_end + 1`（旧客户端：无尾字节或仅有 flags）= LEGACY；声称 0 视为无效。
fn parse_hello_version(buf: &[u8], n: usize, name_end: usize) -> u8 {
    if n <= name_end + 1 {
        PROTOCOL_VERSION_LEGACY
    } else {
        let claimed = buf[name_end + 1];
        if claimed == 0 {
            PROTOCOL_VERSION_LEGACY
        } else {
            claimed
        }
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

///
/// 该字节紧跟媒体能力字节，二者语义物理隔离，禁止再合并回同一 u8。
fn parse_hello_cipher_offer(buf: &[u8], n: usize, name_end: usize) -> Option<u8> {
    if n > name_end + 3 {
        Some(buf[name_end + 3])
    } else {
        None
    }
}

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

// 以下模块按规则 22（单代码文件 ≤800 行）拆出；父模块私有项对子模块可见。
mod approval;
mod handshake;
mod handshake_responder;
pub use self::handshake_responder::*;
// 阶段2a 主机审批协议：待批准清单状态机（主机应用 UI 直接消费；模块文档见 approval.rs）。
pub use self::approval::{ApprovalManager, PendingApproval, DEFAULT_APPROVAL_TIMEOUT};
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_admission;
#[cfg(test)]
mod tests_approval;
#[cfg(test)]
mod tests_cipher;
#[cfg(test)]
mod tests_helpers;
#[cfg(test)]
mod tests_identity_store;
#[cfg(test)]
mod tests_permissions;
#[cfg(test)]
mod tests_pin_lock;
#[cfg(test)]
mod tests_revoke;
pub use self::handshake::*;

///
/// 把这个双层 `Option<Arc<dyn Fn…>>` 直接写在字段/参数上。
pub type AdmissionGate = Arc<dyn Fn(&[u8; 32]) -> Option<(u16, String)> + Send + Sync>;

/// 批准决策：主机对「陌生设备」（信任库无其公钥记录）连接请求的处置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
    /// 加入待批准清单，回客户端 APPROVAL_PENDING detail（客户端退避重试）。
    Pending,
    /// 直接拒绝（指纹曾被拒 / 限速 / 策略不许）。
    Rejected,
}

/// 批准策略钩子：responder 对「陌生设备」（未走 fast_path）连接时调用。
/// 与 [`AdmissionGate`] 同为 `Arc<dyn Fn>`：要读改运行期状态（ApprovalManager 的待批准清单、拒绝记忆、限速）。
/// 未注入 = 旧 PIN 行为（既有 session 测试零影响）。参数：对端长期公钥 + 设备名（供 UI 展示）。
pub type ApprovalPolicy =
    Arc<dyn Fn(&[u8; 32], &str, std::net::SocketAddr) -> ApprovalDecision + Send + Sync>;
