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
/// 默认目标帧率。
pub const DEFAULT_FPS: u32 = 20;
/// 默认 JPEG 编码质量（0-100）。
pub const DEFAULT_JPEG_QUALITY: u8 = 72;
/// 设备发现广播间隔（毫秒）。
pub const DISCOVERY_INTERVAL_MS: u64 = 3000;
/// 设备超时：超过该时长未收到广播视为离线（毫秒）。
pub const DEVICE_TIMEOUT_MS: u64 = 10000;
/// 单帧重组等待超时（毫秒）。
pub const FRAME_ASSEMBLY_TIMEOUT_MS: u64 = 1000;
