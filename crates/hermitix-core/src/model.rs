//! 共享领域模型：角色、设备、输入事件。

use serde::{Deserialize, Serialize};

/// 运行角色。iOS/鸿蒙强制 Client，桌面/Android 可 Dual。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RoleMode {
    /// 仅客户端（接收串流）。
    Client,
    /// 仅主机（提供串流）。
    Host,
    /// 双角色（同进程可同时提供与接收）。
    #[default]
    Dual,
}

impl RoleMode {
    /// 是否具备主机能力。
    pub fn can_host(self) -> bool {
        matches!(self, RoleMode::Host | RoleMode::Dual)
    }
    /// 是否具备客户端能力。
    pub fn can_client(self) -> bool {
        matches!(self, RoleMode::Client | RoleMode::Dual)
    }
}

/// 发现到的可连接设备。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    /// 稳定设备 ID（实例名）。
    pub id: String,
    /// 展示名称。
    pub name: String,
    /// 服务地址。
    pub addr: String,
    /// 服务端口。
    pub port: u16,
    /// 设备能力标签（如 role=host）。
    pub caps: String,
    /// 最近一次看到的时间戳（Unix 毫秒）。
    pub last_seen: u64,
}

/// 输入事件（Client 采集 → 回传 → Host 注入）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum InputEvent {
    /// 鼠标绝对移动（坐标基于视频帧尺寸归一化到 0.0-1.0）。
    MouseMove { nx: f32, ny: f32 },
    /// 鼠标按键：button 0=左 1=右 2=中；down=true 按下。
    MouseButton { button: u8, down: bool },
    /// 鼠标滚轮：dx/dy 为格数。
    Scroll { dx: i32, dy: i32 },
    /// 键盘按键：key 为键名字符串，down=true 按下。
    Key { key: String, down: bool },
    /// 保活心跳（客户端每 2s 发送；注入器忽略，仅用于主机对端存活检测）。
    Keepalive,
}

/// 视频帧头（原始二进制布局见 consts::FRAME_HEADER_LEN）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    pub frame_id: u64,
    pub chunk_index: u16,
    pub chunk_total: u16,
    pub payload_len: u16,
}

/// 媒体载荷类型：帧明文首字节标识，Client 据此选择解码器。
/// 取值同时是线格式上的 kind 字节，新增类型只能追加，不得改既有编号。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaKind {
    /// JPEG（软编回退路径，image crate）。
    Jpeg = 0,
    /// H.264 Annex-B（Media Foundation / 平台硬件编解码优先路径）。
    H264 = 1,
}

impl MediaKind {
    /// 线格式 kind 字节 → 枚举（未知编号返回 None）。
    pub fn from_byte(b: u8) -> Option<Self> {
        match b {
            0 => Some(MediaKind::Jpeg),
            1 => Some(MediaKind::H264),
            _ => None,
        }
    }

    /// 枚举 → 线格式 kind 字节。
    pub fn to_byte(self) -> u8 { self as u8 }

    /// 人类可读名称（UI/日志）。
    pub fn label(self) -> &'static str {
        match self {
            MediaKind::Jpeg => "JPEG",
            MediaKind::H264 => "H.264",
        }
    }
}

/// 帧明文 = kind(1B) + 媒体字节（单端口视频流的载荷格式）。
/// 编码前由 Host 调用，解码前由 Client 调用。
pub fn tag_payload(kind: MediaKind, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + data.len());
    out.push(kind.to_byte());
    out.extend_from_slice(data);
    out
}

/// 拆出 (kind, 媒体字节)；kind 未知返回 None。
pub fn unpack_payload(payload: &[u8]) -> Option<(MediaKind, &[u8])> {
    if payload.is_empty() { return None; }
    let kind = MediaKind::from_byte(payload[0])?;
    Some((kind, &payload[1..]))
}
