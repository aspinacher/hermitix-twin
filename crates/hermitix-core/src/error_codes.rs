//! 错误码**单一真相源**（R-12 研发阶段重构）。
//!
//! ## 为什么要有这个模块
//!
//! 重构前，**三份设计文档 + 一处 FFI 门面**共用同一个错误码命名空间却互相撞号：
//! 例如 `0x2002` 在协议文档里是 `SessionExpired`（SES 域），在 FFI 门面里却是
//! 「泛化协议错」；`PinMismatch`/`PinLocked` 落在 SES 域，而 PIN 类按权威口径属 DIS 域。
//! 壳层按码分流时，「同一个数字两种含义」必然出错。
//!
//! ## 口径（与文档一一对应）
//!
//! 1. **域分段**（高 4 位）：DIS `0x1000`、SES `0x2000`、HST `0x3000`、CLI `0x4000`、
//!    INP `0x5000`、AUD `0x6000`、VID `0x7000`、NET `0x8000`、SEC `0x9000`、
//!    SYS `0xA000`、UI `0xB000`；
//! 2. **具体码**：`AUTHORITY_CODES` 是权威登记（需求细化「公共约定」§0 / 通信协议 §6 /
//!    方案总览 §4.2 三处同步登记），**一个数字只允许一个含义**；
//! 3. **泛化槽**：各域 `0xX00F` = 「该域的泛化错误（具体条件未细分）」——**一次登记的约定**，
//!    不逐码登记；
//! 4. **变体映射**：`ERROR_CODES` 把错误变体名映射到「稳定码 + 所属域 + 别名指向」，
//!    FFI 门面、鸿蒙 NAPI 头文件与机检都从这里取值。
//!
//! 改动本文件必须同步：① 上述三份文档；② `ERROR_CODES` 的消费者；
//! ③ `crates/hermitix-twin/src/doc_audit.rs` 的机检（漏改会当场变红）。

/// 发现域（设备发现 / 配对）。
pub const DOMAIN_DIS: u16 = 0x1000;
/// 会话域（会话建立 / 协商 / 过期）。
pub const DOMAIN_SES: u16 = 0x2000;
/// 主机采集域。
pub const DOMAIN_HST: u16 = 0x3000;
/// 客户端解码域。
pub const DOMAIN_CLI: u16 = 0x4000;
/// 输入注入域。
pub const DOMAIN_INP: u16 = 0x5000;
/// 音频域。
pub const DOMAIN_AUD: u16 = 0x6000;
/// 视频域。
pub const DOMAIN_VID: u16 = 0x7000;
/// 网络域。
pub const DOMAIN_NET: u16 = 0x8000;
/// 安全域（认证 / 互信 / 撤销）。
pub const DOMAIN_SEC: u16 = 0x9000;
/// 系统域（配置 / 权限 / 驱动）。
pub const DOMAIN_SYS: u16 = 0xA000;
/// 界面域。
pub const DOMAIN_UI: u16 = 0xB000;

/// 泛化槽偏移：各域 `0xX00F` = 该域的泛化错误。
pub const GENERIC_SLOT: u16 = 0x000F;

/// 该域的泛化错误码。
pub const fn generic(domain: u16) -> u16 {
    domain | GENERIC_SLOT
}

/// 取码所属域（高 4 位）。
pub const fn domain_of(code: u16) -> u16 {
    code & 0xF000
}
/// 反查：稳定错误码 → 登记名（None = 未登记/旧端自定义码）。
///
/// 用途：把协议里的码**呈现**给用户与维护者（R-25/R-29）——只有码没有名字时，
/// 排查者还得回查登记表；名字 + 码同时出现才有可操作性。
pub fn name_of(code: u16) -> Option<&'static str> {
    // 三张登记表都要查：权限类权威码登记在 AUTHORITY_CODES，反馈类在
    // FEEDBACK_CODES，只查 ERROR_CODES 会漏掉 PERMISSION_DENIED（0xA002）。
    if let Some(entry) = ERROR_CODES.iter().find(|entry| entry.code == code) {
        return Some(entry.name);
    }
    if let Some((name, _)) = AUTHORITY_CODES.iter().find(|(_, c)| *c == code) {
        return Some(name);
    }
    FEEDBACK_CODES
        .iter()
        .find(|(_, c)| *c == code)
        .map(|(name, _)| *name)
}

/// 是否为「某域的泛化槽」形态（低 4 位全为 F）。
pub const fn is_generic_slot(code: u16) -> bool {
    code & GENERIC_SLOT == GENERIC_SLOT
}

// ---- 权威具体码（与三处文档登记一致；新增码须三处同步登记） ----

/// 未发现设备（DIS）。
pub const PEER_NOT_FOUND: u16 = 0x1001;
/// 配对超时（DIS）。
pub const PAIR_TIMEOUT: u16 = 0x1002;
/// 配对码不一致（DIS）：码错，可立即重试。
pub const PIN_MISMATCH: u16 = 0x1003;
/// 配对码错误次数过多已锁定（DIS）：须等待剩余秒数再试（R-12 新增）。
pub const PIN_LOCKED: u16 = 0x1004;
/// 会话数已达上限（SES）。
pub const SESSION_BUSY: u16 = 0x2001;
/// 会话过期（SES）。
pub const SESSION_EXPIRED: u16 = 0x2002;
/// 能力协商失败（SES）。
pub const NEGOTIATION_FAILED: u16 = 0x2003;
/// 角色切换失败（SES）。
pub const ROLE_SWITCH_FAILED: u16 = 0x2004;
/// 捕获初始化失败（HST）。
pub const CAPTURE_INIT_FAILED: u16 = 0x3001;
/// 编码器不支持（HST）。
pub const ENCODER_UNSUPPORTED: u16 = 0x3002;
/// 编码器需重置（HST）。
pub const ENCODER_RESET: u16 = 0x3003;
/// EDID/HDR 不匹配（HST）。
pub const EDID_MISMATCH: u16 = 0x3004;
/// 解码器初始化失败（CLI）。
pub const DECODER_INIT_FAILED: u16 = 0x4001;
/// 渲染失败（CLI）。
pub const RENDER_FAIL: u16 = 0x4003;
/// 虚拟 HID 驱动缺失（INP）。
pub const HID_DRIVER_MISSING: u16 = 0x5001;
/// 物理设备被抢占（INP）。
pub const DEVICE_GRABBED: u16 = 0x5002;
/// 采集设备被占用（AUD）。
pub const CAPTURE_DEVICE_BUSY: u16 = 0x6001;
/// 采样率不匹配（AUD）。
pub const SAMPLE_RATE_MISMATCH: u16 = 0x6002;
/// Opus 初始化失败（AUD）。
pub const OPUS_INIT_FAILED: u16 = 0x6003;
/// 5.1 声道不可用（AUD）。
pub const AUDIO_51_UNAVAILABLE: u16 = 0x6004;
/// 码率超限（VID）。
pub const BITRATE_OVERFLOW: u16 = 0x7001;
/// 分辨率/帧率不支持（VID）。
pub const RES_FPS_UNSUPPORTED: u16 = 0x7002;
/// 解码器不支持（VID）。
pub const DECODE_UNSUPPORTED: u16 = 0x7003;
/// HDR 协商失败（VID）。
pub const HDR_NEGOTIATION: u16 = 0x7004;
/// MTU 过小（NET）。
pub const MTU_TOO_SMALL: u16 = 0x8001;
/// 网络拥塞（NET）。
pub const CONGESTION: u16 = 0x8002;
/// NAT 不可达（NET）。
pub const NAT_UNREACHABLE: u16 = 0x8003;
/// 需要中继（NET）。
pub const RELAY_REQUIRED: u16 = 0x8004;
/// 认证失败（SEC）。
pub const AUTH_FAILED: u16 = 0x9001;
/// 设备已撤销（SEC）：互信被撤销 / 配对码已轮换。
pub const DEVICE_REVOKED: u16 = 0x9002;
/// 配对票据过期（SEC）。
pub const TOKEN_EXPIRED: u16 = 0x9003;
/// 配置损坏/非法（SYS）。
pub const CONFIG_INVALID: u16 = 0xA001;
/// 系统权限被拒（SYS）。
pub const PERMISSION_DENIED: u16 = 0xA002;
/// 唤醒超时（SYS）。
pub const WAKE_TIMEOUT: u16 = 0xA004;
/// 驱动过旧（SYS）。
pub const DRIVER_STALE: u16 = 0xA005;
/// 窗口焦点丢失（UI）。
pub const FOCUS_LOST: u16 = 0xB001;

/// 权威码表（名字 → 码）：与「公共约定 §0 / 通信协议 §6 / 方案总览 §4.2」三处登记一一对应。
///
/// 机检拿它与文档逐条比对；**任何数字只允许一个含义**。
pub const AUTHORITY_CODES: &[(&str, u16)] = &[
    ("PEER_NOT_FOUND", PEER_NOT_FOUND),
    ("PAIR_TIMEOUT", PAIR_TIMEOUT),
    ("PIN_MISMATCH", PIN_MISMATCH),
    ("PIN_LOCKED", PIN_LOCKED),
    ("SESSION_BUSY", SESSION_BUSY),
    ("SESSION_EXPIRED", SESSION_EXPIRED),
    ("NEGOTIATION_FAILED", NEGOTIATION_FAILED),
    ("ROLE_SWITCH_FAILED", ROLE_SWITCH_FAILED),
    ("CAPTURE_INIT_FAILED", CAPTURE_INIT_FAILED),
    ("ENCODER_UNSUPPORTED", ENCODER_UNSUPPORTED),
    ("ENCODER_RESET", ENCODER_RESET),
    ("EDID_MISMATCH", EDID_MISMATCH),
    ("DECODER_INIT_FAILED", DECODER_INIT_FAILED),
    ("RENDER_FAIL", RENDER_FAIL),
    ("HID_DRIVER_MISSING", HID_DRIVER_MISSING),
    ("DEVICE_GRABBED", DEVICE_GRABBED),
    ("CAPTURE_DEVICE_BUSY", CAPTURE_DEVICE_BUSY),
    ("SAMPLE_RATE_MISMATCH", SAMPLE_RATE_MISMATCH),
    ("OPUS_INIT_FAILED", OPUS_INIT_FAILED),
    ("AUDIO_51_UNAVAILABLE", AUDIO_51_UNAVAILABLE),
    ("BITRATE_OVERFLOW", BITRATE_OVERFLOW),
    ("RES_FPS_UNSUPPORTED", RES_FPS_UNSUPPORTED),
    ("DECODE_UNSUPPORTED", DECODE_UNSUPPORTED),
    ("HDR_NEGOTIATION", HDR_NEGOTIATION),
    ("MTU_TOO_SMALL", MTU_TOO_SMALL),
    ("CONGESTION", CONGESTION),
    ("NAT_UNREACHABLE", NAT_UNREACHABLE),
    ("RELAY_REQUIRED", RELAY_REQUIRED),
    ("AUTH_FAILED", AUTH_FAILED),
    ("DEVICE_REVOKED", DEVICE_REVOKED),
    ("TOKEN_EXPIRED", TOKEN_EXPIRED),
    ("CONFIG_INVALID", CONFIG_INVALID),
    ("PERMISSION_DENIED", PERMISSION_DENIED),
    ("WAKE_TIMEOUT", WAKE_TIMEOUT),
    ("DRIVER_STALE", DRIVER_STALE),
    ("FOCUS_LOST", FOCUS_LOST),
];

/// 反馈通道（输入回执 / 主机指令回执）使用的错误码登记（R-18）。
///
/// 口径：反馈通道**不得私造数字**——只能用权威码，或该域的泛化槽 `0xX00F`。
/// 机检（`crates/hermitix-twin/src/error_code_audit.rs`）逐条比对，越界即红。
pub const FEEDBACK_CODES: &[(&str, u16)] = &[
    ("PERMISSION_DENIED", PERMISSION_DENIED),
    ("SYS_GENERIC", generic(DOMAIN_SYS)),
];
/// 错误变体 → 稳定码的登记项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ErrorCodeEntry {
    /// 变体名（与 `HermitixError` 变体、FFI 错误变体同名）。
    pub name: &'static str,
    /// 稳定 u16 码。
    pub code: u16,
    /// 所属域（`DOMAIN_*`）。
    pub domain: u16,
    /// 若本变体**复用**某个权威码，指向权威码名（机检据此验证别名指向的码必须一致）。
    ///
    /// `None` = 使用该域的泛化槽 `0xX00F`。
    pub alias_of: Option<&'static str>,
}

/// 错误变体映射表：FFI 门面 / 鸿蒙 NAPI 头文件 / 机检的共同口径。
///
/// 说明：
/// - `Capture` 与 `Encode` 同落 HST 域泛化槽 `0x300F`：**变体名区分**，
///   码只表示「主机采集域的泛化错误」；
/// - `Media` 跨音视频两域，暂落 VID 域泛化槽（**已知近似**，拆分该变体另立项）；
/// - `TrustRevoked` 复用 SEC 域 `DeviceRevoked`（0x9002），壳层据此区分
///   「被撤销」与「其他协议错」（R-11 撤销语义的兑现）。
pub const ERROR_CODES: &[ErrorCodeEntry] = &[
    ErrorCodeEntry {
        name: "InvalidArgument",
        code: generic(DOMAIN_SYS),
        domain: DOMAIN_SYS,
        alias_of: None,
    },
    ErrorCodeEntry {
        name: "Protocol",
        code: generic(DOMAIN_SES),
        domain: DOMAIN_SES,
        alias_of: None,
    },
    ErrorCodeEntry {
        name: "Capture",
        code: generic(DOMAIN_HST),
        domain: DOMAIN_HST,
        alias_of: None,
    },
    ErrorCodeEntry {
        name: "Encode",
        code: generic(DOMAIN_HST),
        domain: DOMAIN_HST,
        alias_of: None,
    },
    ErrorCodeEntry {
        name: "Decode",
        code: generic(DOMAIN_CLI),
        domain: DOMAIN_CLI,
        alias_of: None,
    },
    ErrorCodeEntry {
        name: "Media",
        code: generic(DOMAIN_VID),
        domain: DOMAIN_VID,
        alias_of: None,
    },
    ErrorCodeEntry {
        name: "Config",
        code: CONFIG_INVALID,
        domain: DOMAIN_SYS,
        alias_of: Some("CONFIG_INVALID"),
    },
    ErrorCodeEntry {
        name: "Discovery",
        code: generic(DOMAIN_DIS),
        domain: DOMAIN_DIS,
        alias_of: None,
    },
    ErrorCodeEntry {
        name: "Input",
        code: generic(DOMAIN_INP),
        domain: DOMAIN_INP,
        alias_of: None,
    },
    ErrorCodeEntry {
        name: "Network",
        code: generic(DOMAIN_NET),
        domain: DOMAIN_NET,
        alias_of: None,
    },
    ErrorCodeEntry {
        name: "PinMismatch",
        code: PIN_MISMATCH,
        domain: DOMAIN_DIS,
        alias_of: Some("PIN_MISMATCH"),
    },
    ErrorCodeEntry {
        name: "PinLocked",
        code: PIN_LOCKED,
        domain: DOMAIN_DIS,
        alias_of: Some("PIN_LOCKED"),
    },
    ErrorCodeEntry {
        name: "TrustRevoked",
        code: DEVICE_REVOKED,
        domain: DOMAIN_SEC,
        alias_of: Some("DEVICE_REVOKED"),
    },
];

/// 按变体名查稳定码。
pub fn code_of(name: &str) -> Option<u16> {
    ERROR_CODES
        .iter()
        .find(|entry| entry.name == name)
        .map(|entry| entry.code)
}

/// 按变体名查登记项。
pub fn entry_of(name: &str) -> Option<&'static ErrorCodeEntry> {
    ERROR_CODES.iter().find(|entry| entry.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn authority_codes_have_unique_numbers() {
        let mut seen = BTreeSet::new();
        for (name, code) in AUTHORITY_CODES {
            assert!(
                seen.insert(*code),
                "权威码撞号：{name} 与其他名字共用 {code:#06X}"
            );
        }
        assert_eq!(seen.len(), AUTHORITY_CODES.len());
    }

    #[test]
    fn authority_codes_live_in_their_domain() {
        for (name, code) in AUTHORITY_CODES {
            let domain = domain_of(*code);
            assert!(
                (domain & 0xF000) == domain,
                "{name} 的码 {code:#06X} 不在任一域内"
            );
            assert!(
                !is_generic_slot(*code),
                "{name} 是具体码，不能占泛化槽 {code:#06X}"
            );
        }
    }

    #[test]
    fn error_table_codes_match_declared_domain() {
        for entry in ERROR_CODES {
            assert_eq!(
                domain_of(entry.code),
                entry.domain,
                "{} 的码 {:#06X} 与声明域 {:#06X} 不符",
                entry.name,
                entry.code,
                entry.domain
            );
        }
    }

    #[test]
    fn alias_entries_point_at_the_same_authority_number() {
        for entry in ERROR_CODES {
            let Some(alias) = entry.alias_of else {
                // 非别名必须落该域泛化槽。
                assert_eq!(
                    entry.code,
                    generic(entry.domain),
                    "{} 既没有别名指向，就必须是该域泛化槽",
                    entry.name
                );
                continue;
            };
            let authority = AUTHORITY_CODES
                .iter()
                .find(|(name, _)| *name == alias)
                .unwrap_or_else(|| panic!("{} 指向不存在的权威码 {alias}", entry.name));
            assert_eq!(
                authority.1, entry.code,
                "{} 复用 {alias} 时码值必须一致",
                entry.name
            );
        }
    }

    #[test]
    fn specific_codes_are_not_shared_by_two_variants() {
        let mut owners: BTreeSet<(u16, &'static str)> = BTreeSet::new();
        for entry in ERROR_CODES {
            if is_generic_slot(entry.code) {
                continue;
            }
            assert!(
                owners.insert((entry.code, entry.name)),
                "具体码 {:#06X} 被多个变体占用：{}",
                entry.code,
                entry.name
            );
        }
    }
}
