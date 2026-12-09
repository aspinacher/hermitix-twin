//! HDR 策略裁决（R-5）：把「双端显示配置」里的 `HdrMode` 真正接进运行期发送门。
//!
//! 背景（设计 §4.4）：「hdr：双方都支持才启用，否则 SDR」。此前 `HdrMode`
//! 只被保存与展示，运行期裁决（`runtime/pipe.rs`）完全不看它——用户选
//! 「强制 SDR」仍可能发出 HDR10/HEVC 链，选「强制 HDR」也不会因源不支持
//! 而回落告知。本模块给出**唯一裁决口径**：
//!
//! ```text
//! 主机模式 × 客户端请求 × 源/能力事实 → Enabled | Disabled(原因)
//! ```
//!
//! 裁决顺序即「谁说话更算数」：主机显式策略 → 客户端显式请求 → 源是否 HDR
//! → 传输/编码能力。任一环不满足都**回落 SDR 并给出原因**，绝不谎报 HDR。

use crate::config::VideoEncoderChoice;
use crate::display_profile::HdrMode;

/// HELLO 媒体协商字节里「客户端 HDR 请求」所占的位（bit1-2）。
///
/// bit0 是 HEVC 解码能力（`HELLO_CAP_FLAG_HEVC`），两者位段不重叠：
/// 能力位回答「能不能解」，请求位回答「想不想要」。
pub const HDR_REQUEST_SHIFT: u8 = 1;
/// 客户端 HDR 请求位的掩码（未移位）。
pub const HDR_REQUEST_MASK: u8 = 0b11;

impl HdrMode {
    /// 线上编码：Auto = 0。
    pub const WIRE_BITS_AUTO: u8 = 0;
    /// 线上编码：Sdr = 1。
    pub const WIRE_BITS_SDR: u8 = 1;
    /// 线上编码：Hdr = 2。
    pub const WIRE_BITS_HDR: u8 = 2;
    /// 线上编码：3 保留（未知请求）——解码为 `None`，由调用方显式兜底。
    pub const WIRE_BITS_RESERVED: u8 = 3;

    /// 本模式对应的线上位值。
    pub fn wire_bits(self) -> u8 {
        match self {
            HdrMode::Auto => Self::WIRE_BITS_AUTO,
            HdrMode::Sdr => Self::WIRE_BITS_SDR,
            HdrMode::Hdr => Self::WIRE_BITS_HDR,
        }
    }

    /// 解析线上位值；保留值（3）返回 `None`——**不静默折叠成默认值**。
    pub fn from_wire_bits(bits: u8) -> Option<Self> {
        match bits {
            Self::WIRE_BITS_AUTO => Some(HdrMode::Auto),
            Self::WIRE_BITS_SDR => Some(HdrMode::Sdr),
            Self::WIRE_BITS_HDR => Some(HdrMode::Hdr),
            _ => None,
        }
    }
}

/// 把客户端 HDR 请求写进媒体协商字节（保留其余位，如 HEVC 能力位）。
pub fn pack_hdr_request(media_caps: u8, mode: HdrMode) -> u8 {
    let cleared = media_caps & !(HDR_REQUEST_MASK << HDR_REQUEST_SHIFT);
    cleared | (mode.wire_bits() << HDR_REQUEST_SHIFT)
}

/// 从媒体协商字节取客户端 HDR 请求；保留值返回 `None`（未知请求）。
pub fn unpack_hdr_request(media_caps: u8) -> Option<HdrMode> {
    HdrMode::from_wire_bits((media_caps >> HDR_REQUEST_SHIFT) & HDR_REQUEST_MASK)
}

/// HDR 链路未启用的原因（用于日志与用户可见状态行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HdrDisabledReason {
    /// 主机侧配置为「强制 SDR」。
    HostForcedSdr,
    /// 客户端请求 SDR（客户端不需要 HDR 流）。
    ClientRequestedSdr,
    /// 客户端 HDR 请求位无法识别（保留值）——保守按「不请求 HDR」处理。
    ClientRequestUnknown,
    /// 采集源当前不是 HDR（桌面未开 HDR）。
    SourceNotHdr,
    /// 双方有人强制 HDR，但采集源不支持 HDR → 回落 SDR 并**告知用户**。
    ForcedHdrUnsupportedBySource,
    /// 对端未上报 HEVC Main10 解码能力（旧客户端）。
    PeerNoHevc,
    /// 协议未协商到 v2（无 FrameMeta 载体）。
    ProtocolTooOld,
    /// 用户显式选了 8bit 编码档（H264Hw/JpegSw）。
    EncoderChoiceNotAuto,
    /// 本机没有 HEVC Main10 编码器。
    EncoderUnavailable,
    /// HDR 管线组装/试采失败（能力具备但落地失败）。
    PipelineUnavailable,
}

impl HdrDisabledReason {
    /// 人话标签（状态行/日志直出）。
    pub fn label(self) -> &'static str {
        match self {
            HdrDisabledReason::HostForcedSdr => "主机设置「强制 SDR」",
            HdrDisabledReason::ClientRequestedSdr => "客户端请求 SDR",
            HdrDisabledReason::ClientRequestUnknown => "客户端 HDR 请求无法识别",
            HdrDisabledReason::SourceNotHdr => "采集源不是 HDR",
            HdrDisabledReason::ForcedHdrUnsupportedBySource => "强制 HDR 但采集源不是 HDR",
            HdrDisabledReason::PeerNoHevc => "对端不支持 HEVC Main10",
            HdrDisabledReason::ProtocolTooOld => "协议未协商到 v2",
            HdrDisabledReason::EncoderChoiceNotAuto => "编码档位不是「自动」",
            HdrDisabledReason::EncoderUnavailable => "本机无 HEVC Main10 编码器",
            HdrDisabledReason::PipelineUnavailable => "HDR 管线不可用",
        }
    }
}

/// HDR 链路裁决结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HdrDecision {
    /// 启用 HEVC Main10 HDR 链。
    Enabled,
    /// 回落 SDR，携带原因。
    Disabled(HdrDisabledReason),
}

impl HdrDecision {
    /// 是否启用 HDR 链。
    pub fn is_enabled(self) -> bool {
        matches!(self, HdrDecision::Enabled)
    }

    /// 未启用时的原因（启用时为 `None`）。
    pub fn reason(self) -> Option<HdrDisabledReason> {
        match self {
            HdrDecision::Enabled => None,
            HdrDecision::Disabled(r) => Some(r),
        }
    }
}

/// 裁决 HDR 链路是否启用（纯函数，无 IO，可单测）。
///
/// 参数：
/// - `host_mode`：主机侧配置（`host_display.profile.hdr`）；
/// - `client_request`：客户端请求（来自 HELLO 媒体协商字节）；`None` = 线上
///   请求位是保留值/无法识别——保守按「不请求 HDR」处理，不静默当成 Auto；
/// - `desktop_hdr`：采集源当前是否 HDR；
/// - `peer_supports_hevc`：对端是否上报 HEVC Main10 解码能力；
/// - `protocol_v2`：是否协商到协议 v2；
/// - `encoder_choice`：编码档位；
/// - `hevc_available`：本机是否有 HEVC Main10 编码器。
pub fn resolve_hdr_decision(
    host_mode: HdrMode,
    client_request: Option<HdrMode>,
    desktop_hdr: bool,
    peer_supports_hevc: bool,
    protocol_v2: bool,
    encoder_choice: VideoEncoderChoice,
    hevc_available: bool,
) -> HdrDecision {
    // ① 主机显式策略优先：选「强制 SDR」就不发 HDR，哪怕源与客户端都支持。
    if host_mode == HdrMode::Sdr {
        return HdrDecision::Disabled(HdrDisabledReason::HostForcedSdr);
    }
    // ② 客户端请求：无法识别（保留值）→ 保守不发 HDR；显式 SDR → 同样不发。
    match client_request {
        None => return HdrDecision::Disabled(HdrDisabledReason::ClientRequestUnknown),
        Some(HdrMode::Sdr) => return HdrDecision::Disabled(HdrDisabledReason::ClientRequestedSdr),
        Some(HdrMode::Auto) | Some(HdrMode::Hdr) => {}
    }
    // ③ 源必须是 HDR：Auto 与强制 HDR 都要求源支持；**有人强制 HDR 时用专门
    //    原因告知**（回落 SDR，不谎报 HDR，也不让用户以为是别的原因）。
    if !desktop_hdr {
        let forced = host_mode == HdrMode::Hdr || client_request == Some(HdrMode::Hdr);
        return HdrDecision::Disabled(if forced {
            HdrDisabledReason::ForcedHdrUnsupportedBySource
        } else {
            HdrDisabledReason::SourceNotHdr
        });
    }
    // ④ 传输与编码能力门：缺一即回落。
    if !peer_supports_hevc {
        return HdrDecision::Disabled(HdrDisabledReason::PeerNoHevc);
    }
    if !protocol_v2 {
        return HdrDecision::Disabled(HdrDisabledReason::ProtocolTooOld);
    }
    if !matches!(encoder_choice, VideoEncoderChoice::Auto) {
        return HdrDecision::Disabled(HdrDisabledReason::EncoderChoiceNotAuto);
    }
    if !hevc_available {
        return HdrDecision::Disabled(HdrDisabledReason::EncoderUnavailable);
    }
    HdrDecision::Enabled
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 正例：双方 Auto、源 HDR、能力齐备 → 启用 HDR 链。
    #[test]
    fn all_conditions_met_enables_hdr() {
        assert_eq!(
            resolve_hdr_decision(
                HdrMode::Auto,
                Some(HdrMode::Auto),
                true,
                true,
                true,
                VideoEncoderChoice::Auto,
                true
            ),
            HdrDecision::Enabled
        );
    }

    /// 正例：双方都强制 HDR、源 HDR、能力齐备 → 仍启用（强制不降低能力要求）。
    #[test]
    fn both_sides_force_hdr_enables_hdr_when_source_is_hdr() {
        assert_eq!(
            resolve_hdr_decision(
                HdrMode::Hdr,
                Some(HdrMode::Hdr),
                true,
                true,
                true,
                VideoEncoderChoice::Auto,
                true
            ),
            HdrDecision::Enabled
        );
    }

    /// 反例：主机「强制 SDR」→ 不得启用 HDR（哪怕源与客户端都想要）。
    #[test]
    fn host_forced_sdr_disables_hdr() {
        assert_eq!(
            resolve_hdr_decision(
                HdrMode::Sdr,
                Some(HdrMode::Hdr),
                true,
                true,
                true,
                VideoEncoderChoice::Auto,
                true
            ),
            HdrDecision::Disabled(HdrDisabledReason::HostForcedSdr)
        );
    }

    /// 反例：客户端请求 SDR → 不得启用 HDR。
    #[test]
    fn client_requested_sdr_disables_hdr() {
        assert_eq!(
            resolve_hdr_decision(
                HdrMode::Auto,
                Some(HdrMode::Sdr),
                true,
                true,
                true,
                VideoEncoderChoice::Auto,
                true
            ),
            HdrDecision::Disabled(HdrDisabledReason::ClientRequestedSdr)
        );
    }

    /// 反例：源不是 HDR → 强制 HDR 也必须回落 SDR 并给出原因（不谎报 HDR）。
    #[test]
    fn forced_hdr_falls_back_when_source_is_not_hdr() {
        assert_eq!(
            resolve_hdr_decision(
                HdrMode::Hdr,
                Some(HdrMode::Hdr),
                false,
                true,
                true,
                VideoEncoderChoice::Auto,
                true
            ),
            HdrDecision::Disabled(HdrDisabledReason::ForcedHdrUnsupportedBySource)
        );
    }

    /// 反例：双方都 Auto 但源不是 HDR → 普通 SourceNotHdr（不是强制回落）。
    #[test]
    fn auto_sides_with_non_hdr_source_report_plain_reason() {
        assert_eq!(
            resolve_hdr_decision(
                HdrMode::Auto,
                Some(HdrMode::Auto),
                false,
                true,
                true,
                VideoEncoderChoice::Auto,
                true
            ),
            HdrDecision::Disabled(HdrDisabledReason::SourceNotHdr)
        );
    }

    /// 反例：能力门缺一即回落，各自原因互不串味。
    #[test]
    fn capability_gates_each_report_own_reason() {
        let base = |peer: bool, v2: bool, enc: VideoEncoderChoice, hevc: bool| {
            resolve_hdr_decision(
                HdrMode::Auto,
                Some(HdrMode::Auto),
                true,
                peer,
                v2,
                enc,
                hevc,
            )
        };
        assert_eq!(
            base(false, true, VideoEncoderChoice::Auto, true),
            HdrDecision::Disabled(HdrDisabledReason::PeerNoHevc)
        );
        assert_eq!(
            base(true, false, VideoEncoderChoice::Auto, true),
            HdrDecision::Disabled(HdrDisabledReason::ProtocolTooOld)
        );
        assert_eq!(
            base(true, true, VideoEncoderChoice::H264Hw, true),
            HdrDecision::Disabled(HdrDisabledReason::EncoderChoiceNotAuto)
        );
        assert_eq!(
            base(true, true, VideoEncoderChoice::JpegSw, true),
            HdrDecision::Disabled(HdrDisabledReason::EncoderChoiceNotAuto)
        );
        assert_eq!(
            base(true, true, VideoEncoderChoice::Auto, false),
            HdrDecision::Disabled(HdrDisabledReason::EncoderUnavailable)
        );
    }

    /// 反例：客户端请求位是保留值（无法识别）→ 保守不发 HDR，并给出专属原因，
    /// 不得静默折叠成 Auto 而照发 HDR。
    #[test]
    fn unknown_client_request_disables_hdr() {
        assert_eq!(
            resolve_hdr_decision(
                HdrMode::Auto,
                None,
                true,
                true,
                true,
                VideoEncoderChoice::Auto,
                true
            ),
            HdrDecision::Disabled(HdrDisabledReason::ClientRequestUnknown)
        );
    }

    /// 线上编码往返：Auto/Sdr/Hdr 三态各自可还原。
    #[test]
    fn wire_bits_roundtrip() {
        for mode in [HdrMode::Auto, HdrMode::Sdr, HdrMode::Hdr] {
            assert_eq!(HdrMode::from_wire_bits(mode.wire_bits()), Some(mode));
        }
    }

    /// 反例：保留值必须解码为 None，不得静默折叠成 Auto。
    #[test]
    fn reserved_wire_value_is_not_silently_defaulted() {
        assert_eq!(HdrMode::from_wire_bits(HdrMode::WIRE_BITS_RESERVED), None);
    }

    /// 打包/解包：请求位与 HEVC 能力位互不干扰。
    #[test]
    fn pack_preserves_hevc_capability_bit() {
        const HEVC: u8 = 0x01;
        let packed = pack_hdr_request(HEVC, HdrMode::Hdr);
        assert_eq!(packed & HEVC, HEVC, "HEVC 能力位必须保留");
        assert_eq!(unpack_hdr_request(packed), Some(HdrMode::Hdr));
        assert_eq!(
            unpack_hdr_request(pack_hdr_request(HEVC, HdrMode::Sdr)),
            Some(HdrMode::Sdr)
        );
        assert_eq!(unpack_hdr_request(HEVC), Some(HdrMode::Auto));
    }
}
