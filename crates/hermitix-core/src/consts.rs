//! 全局常量：端口、超时、帧协议参数。
//! 对齐《方案总览》与《通信协议》裁决：主协议单端口 48010，ALPN hxp/1。
//! M2-T01 起原型完成端口收敛：握手 / 视频 / 输入全部走 48010，
//! 由 `hermitix_transport::secure::stream_kind` 按 magic + stream 字节分流。

/// 主服务 UDP 端口（Hermitix 自有协议的唯入口：握手 + 视频 + 输入分流复用；
/// QUIC 落地前由 UDP 承载，语义等同于设计裁决的单端口 48010）。
pub const DEFAULT_PORT: u16 = 48010;
/// mDNS 服务类型（对齐设计裁决 `_hermitix-host._tcp.local`）。
pub const SERVICE_TYPE: &str = "_hermitix-host._tcp.local.";
/// 帧 magic，用于校验包来源，4 字节 "HXP1"。
pub const FRAME_MAGIC: [u8; 4] = *b"HXP1";
/// 加密帧 magic，标识该帧 payload 经 AEAD 加密。
pub const SECURE_MAGIC: [u8; 4] = *b"HXS1";
/// 单个 UDP 数据报最大负载（避免 IP 分片，留足余量）。
pub const CHUNK_PAYLOAD_MAX: usize = 1400;
/// 视频帧头长度：magic(4) + frame_id(u64) + idx(u16) + total(u16) + len(u16) = 18。
pub const FRAME_HEADER_LEN: usize = 18;
/// 默认目标帧率（v0.4.0.1：20 → 30；30 是串流跟手性的行业保底值，
/// CPU 采集路径在 1080p 下仍有足够余量，卡顿用户可在设置页调回 15/20）。
pub const DEFAULT_FPS: u32 = 30;
/// 默认画质（0-100；v0.4.0.1：72 → 80。同时驱动 JPEG 回退编码与
/// H.264 自动码率估算（w*h*4*quality/80），80 档 1080p ≈ 8.3 Mbps）。
pub const DEFAULT_JPEG_QUALITY: u8 = 80;
/// 默认 GOP 关键帧间隔（秒）：1 = 约 1 秒一个关键帧（v0.4.2 起从「每帧
/// IDR」调整——每帧 IDR 在原生 1080p/30fps 下把 30% 以上预算耗在帧内编码上，
/// 1 秒 GOP 是局域网串流的行业基线；0 = 每帧 IDR（旧行为，设置页可切回）。
/// 换算帧数 = 秒 × fps（runtime::keyframe_interval_frames）。
pub const DEFAULT_KEYFRAME_SECS: u32 = 1;
/// 设备发现广播间隔（毫秒）。
pub const DISCOVERY_INTERVAL_MS: u64 = 3000;
/// 设备超时：超过该时长未收到广播视为离线（毫秒）。
pub const DEVICE_TIMEOUT_MS: u64 = 30000;
/// 单帧重组等待超时（毫秒）。
pub const FRAME_ASSEMBLY_TIMEOUT_MS: u64 = 1000;

/// 线上协议版本（HXP1 握手协商）：v1 = v0.5.x 既有语义（输入仅
/// Mouse/Key/Scroll，视频无元数据）。
pub const PROTOCOL_VERSION_LEGACY: u8 = 1;
/// 当前线上协议版本（v0.6 起）：新增 Chord/Nack/Touch 输入族与
/// FrameMeta 帧元数据（位深/色彩空间/display_slot）。
/// 新增协议结构必须与版本号一起升级：协商结果 = min(本端, 对端)，
/// 低版本端显式降级（不发送、不解析新结构）。
pub const PROTOCOL_VERSION: u8 = 2;
/// 帧元数据尾随段魔数（v0.6）：媒体载荷尾部 `meta JSON | HXFM(4) | json_len(2 BE)`。
/// 仅协商版本 ≥ 2 的端会附加/解析该段。
pub const FRAME_META_MAGIC: [u8; 4] = *b"HXFM";

/// 双端版本协商：取较小值。对端声称 0 视为无效，按 LEGACY 处理
/// （协议版本从 1 起编）；对端声称更高版本时按本端能力降级。
pub fn negotiate_version(local: u8, peer: u8) -> u8 {
    local.min(peer).max(PROTOCOL_VERSION_LEGACY)
}
