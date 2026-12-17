//! 共享领域模型：角色、设备、输入事件。

use crate::consts::FRAME_META_MAGIC;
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

/// 修饰键位掩码（按键映射 D1，协议 v2）：线上为 1 字节位掩码。
/// 位序与按下顺序一致（CTRL→ALT→SHIFT→WIN），新增位只能追加。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Mods(u8);

impl Mods {
    pub const CTRL: Mods = Mods(0x01);
    pub const ALT: Mods = Mods(0x02);
    pub const SHIFT: Mods = Mods(0x04);
    pub const WIN: Mods = Mods(0x08);

    /// 空修饰（无修饰组合；const 语境替代 `Mods::default()`——派生 Default 非 const）。
    pub const NONE: Mods = Mods(0x00);

    /// 全部修饰位（按下顺序 = 位序，执行器按此序按下、逆序释放）。
    pub const PRESS_ORDER: [Mods; 4] = [Mods::CTRL, Mods::ALT, Mods::SHIFT, Mods::WIN];

    pub const fn bits(self) -> u8 {
        self.0
    }
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
    pub const fn contains(self, other: Mods) -> bool {
        self.0 & other.0 == other.0
    }
    pub const fn union(self, other: Mods) -> Mods {
        Mods(self.0 | other.0)
    }
    pub const fn difference(self, other: Mods) -> Mods {
        Mods(self.0 & !other.0)
    }

    /// 本掩码内的修饰位，按按下顺序展开（执行器用）。
    pub fn press_sequence(self) -> impl Iterator<Item = Mods> {
        Self::PRESS_ORDER
            .into_iter()
            .filter(move |m| self.contains(*m))
    }

    /// 释放顺序 = 按下顺序的逆序（Q1 跨平台稳定修饰时序）。
    pub fn release_sequence(self) -> impl Iterator<Item = Mods> {
        Self::PRESS_ORDER
            .into_iter()
            .filter(move |m| self.contains(*m))
            .rev()
    }

    /// 中文展示名（UI/日志直出），如 "Ctrl+Alt"；空集返回 "无"。
    pub fn label(self) -> String {
        if self.is_empty() {
            return "无".into();
        }
        let mut parts: Vec<&str> = Vec::new();
        if self.contains(Self::CTRL) {
            parts.push("Ctrl");
        }
        if self.contains(Self::ALT) {
            parts.push("Alt");
        }
        if self.contains(Self::SHIFT) {
            parts.push("Shift");
        }
        if self.contains(Self::WIN) {
            parts.push("Win");
        }
        parts.join("+")
    }
}

/// 组合事件相位（按键映射 D1，协议 v2）：Tap = 主机侧一次完整按键序列
/// （按下修饰 → 按下并释放键 → 逆序释放修饰，原子执行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Down,
    Up,
    Tap,
}

/// 触摸相位（R3，协议 v2）：单指/双指手势采集的 Down/Move/Up。
/// 与组合的 [`Phase`] 分开定义——触摸没有 Tap 语义，组合没有 Move 语义。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TouchPhase {
    Down,
    Move,
    Up,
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
    /// 协议 v2 起，带修饰的按键优先走 [`InputEvent::Chord`]；本变体保留
    /// 用于无修饰直通（两形态等价转换见 [`InputEvent::chord_from_key`]）。
    Key { key: String, down: bool },
    /// 键盘组合（按键映射 D1，协议 v2）：修饰位掩码 + 可选键名 + 相位。
    /// key=None 表示裸修饰持/放事件（keymap 把修饰键当按住用）。
    /// 旧端收到本变体反序列化失败按丢包处理（不崩溃）；协商版本 < 2
    /// 时新端显式降级、不发送。
    Chord {
        mods: Mods,
        key: Option<String>,
        phase: Phase,
    },
    /// 主机→客户端回执（Q5，协议 v2）：该 seq 号的输入事件不可执行
    /// （未知键名/不支持组合），客户端以此弹 3 秒非模态提示。
    /// `reason` = 主机侧分类文案（对端不支持该键/该组合/其他注入失败），
    /// 旧端载荷缺该字段时反序列化为空串（`#[serde(default)]` 兼容）。
    Nack {
        seq: u32,
        #[serde(default)]
        reason: String,
        #[serde(default)]
        code: u16,
    },
    /// 触摸事件（R3，协议 v2）：归一化坐标与鼠标同基准，pressure 0.0-1.0。
    /// id 为触点序号（单指/双指手势由客户端采集层区分）。
    Touch {
        id: u32,
        phase: TouchPhase,
        nx: f32,
        ny: f32,
        pressure: f32,
    },
    /// 保活心跳（客户端每 2s 发送；注入器忽略，仅用于主机对端存活检测）。
    Keepalive,
}

impl InputEvent {
    /// 既有 `Key` 事件的等价 Chord 形态（D1：Key ≡ Chord{空修饰, Some(key), Down/Up}）。
    pub fn chord_from_key(key: &str, down: bool) -> InputEvent {
        InputEvent::Chord {
            mods: Mods::default(),
            key: Some(key.to_string()),
            phase: if down { Phase::Down } else { Phase::Up },
        }
    }
}

/// 协议键名 → 修饰键位（按键映射 D3）。与客户端采集 `key_name`、主机注入器
/// `key_from_name` 同一套旧键名字典；D6 键名标准对齐（Web KeyboardEvent.code
/// 子集）属按键映射 P3 迁移期，本表届时随字典整体切换、语义不变。
pub fn modifier_for_key(name: &str) -> Option<Mods> {
    match name {
        "ctrl" => Some(Mods::CTRL),
        "alt" => Some(Mods::ALT),
        "shift" => Some(Mods::SHIFT),
        "win" => Some(Mods::WIN),
        _ => None,
    }
}

/// 本地修饰键状态机（按键映射 D3）：GTK keyval 会在修饰后变形
/// （Ctrl+A 变 U+0001），只有自维护状态机才能还原用户在组合里真实按下的修饰。
/// 规则：非修饰键**按下时刻**读取的快照即组合（不受随后松开时序影响）；
/// 修饰键重复键入入集去重；窗口失焦（focus-out）清空集合防粘滞。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ModState {
    mods: Mods,
}

impl ModState {
    pub fn new() -> Self {
        Self::default()
    }

    /// 当前修饰集快照（采集侧在非修饰键按下/松开时刻读取）。
    pub fn snapshot(self) -> Mods {
        self.mods
    }

    /// 修饰键按下：置位该修饰（重复键入幂等）。返回置位后的全集。
    /// 非修饰键调用无副作用（仍是当前集快照）。
    pub fn press(&mut self, name: &str) -> Mods {
        if let Some(m) = modifier_for_key(name) {
            self.mods = self.mods.union(m);
        }
        self.mods
    }

    /// 修饰键松开：清除该修饰位。返回清除后的全集。
    /// 非修饰键调用无副作用。
    pub fn release(&mut self, name: &str) -> Mods {
        if let Some(m) = modifier_for_key(name) {
            self.mods = self.mods.difference(m);
        }
        self.mods
    }

    /// 窗口失焦/会话结束：清空（防「按住修饰切走再回来」粘滞）。
    pub fn clear(&mut self) {
        self.mods = Mods::default();
    }
}

/// 主机指令（R3 一键重启，F-LOGIN-UNLOCK，协议 v2 追加流）：客户端在
/// 观看页发起，主机侧短消息执行。**不含任何凭证类载荷**。
/// 载荷经 AEAD 加密通道（input_key 域）传输，seq 严格递增防重放。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostCommand {
    /// 立即重启被控端（主机执行 `ExitWindowsEx(EWX_REBOOT|EWX_FORCE)`，
    /// 失败回落 `shutdown /r /t 0`；进程退出即在途会话自然终止）。
    Reboot,
    ///
    /// 客户端「看主机哪块屏」是个请求，主机才是真正拥有那些屏的一方；
    /// 本指令把客户端的意图传给主机，主机据此改采集源（会话内重配，
    /// 不拆除会话）。
    ///
    /// 不会因未知变体崩掉，而是得到 None 交由上层判「不支持」。
    /// 不会因未知变体崩掉，而是得到 None 交由上层判「不支持」。
    SetCaptureMonitor {
        /// 目标显示器索引（`hermitix_capture::enumerate_monitors` 枚举序）。
        index: u32,
    },
    /// 协议 §10「密钥轮换」请求（客户端 → 主机，控制通道 C0）。
    ///
    Rekey {
        payload_hex: String,
    },
    RekeyAck {
        ack: RekeyAck,
    },
    SessionClose {
        reason: String,
    },
    /// 应用目录查询（AppTile 数据链路②b，客户端 → 主机，无载荷）：
    /// 主机读 apps.json 后经指令回执的 `payload` 域回 `Vec<AppEntry>`
    /// serde JSON。不识别本变体的旧主机在反序列化处丢包（静默）——
    /// 客户端侧以协议版本门显式拒绝旧版本对端，不空等回执。
    ListApps,
    /// 应用窗口采集目标（AppTile 数据链路②c + B 启动语义，客户端 → 主机，带载荷）：
    /// `app_id = "desktop"`（[`CAPTURE_TARGET_DESKTOP`]）→ 回桌面采集（默认态）；
    /// 其余 id = 目录条目——**B 启动语义（Moonlight 模型）**：条目已有可见窗口 →
    /// 主机切采集源到该窗口（PrintWindow）；无窗口 → 主机按条目 command 启动进程
    /// 并等窗 ≤10s 后切换（进程即退/超窗/程序不可解析 → 拒收）。**线格式零变更**
    ///（本变体为 v2 既有变体——无新类型、无版本门）。回执复用指令回执通道：
    /// `payload` 域回传目标 echo JSON `{"app_id":"…"}`（客户端 start_app 等待槽
    /// 据此分流）。不识别本变体的旧主机在反序列化处丢包（静默）——客户端以
    /// 协议版本门拒绝 v1 对端；丢包走客户端超时兜底（START_APP_TIMEOUT 15s，
    /// 无线上能力协商）。
    CaptureTarget {
        /// 目标应用 id（目录条目 id；`"desktop"` 为保留 id = 桌面采集）。
        app_id: String,
    },
}

/// 采集目标保留 id（②c）：`"desktop"` = 回桌面采集（默认态）。
/// 客户端可把这个 id 原样传给 [`HostCommand::CaptureTarget`]；其余 id
/// 一律按应用目录条目解释。
pub const CAPTURE_TARGET_DESKTOP: &str = "desktop";

/// 协议 §10「密钥轮换」确认（主机 → 客户端，控制通道 C0）。
///
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RekeyAck {
    /// 响应方的新 ephemeral 公钥（32 字节）。
    pub new_pub: [u8; 32],
    pub switch_at_seq: u64,
}

/// 主机指令回执（R3，Host → Client，av_key 域回传）：分类 + 人话说明。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostCommandOutcome {
    /// 指令已受理，主机正在重启（回执先行发送，随后主机执行重启）。
    Accepted,
    /// 主机不支持/无法执行（非 Windows、无权限、其他系统错误）。
    Unsupported,
}

impl HostCommandOutcome {
    /// 结果的一句话标签（客户端状态行直出）。
    pub fn label(self) -> &'static str {
        match self {
            // 于是「切换采集显示器」也被告知主机要重启（假消息）。具体结论看 detail。
            HostCommandOutcome::Accepted => "主机已受理",
            HostCommandOutcome::Unsupported => "主机无法执行",
        }
    }
}

/// 主机指令结果回执（R3，Host → Client）：`outcome` 定性、`detail` 人话细化。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostCommandReport {
    pub outcome: HostCommandOutcome,
    pub detail: String,
    /// 拒绝类回执应带上权威码（如 `PERMISSION_DENIED` 0xA002），供跨版本对齐。
    #[serde(default)]
    pub code: u16,
    /// 数据载荷（JSON 字符串）：仅带数据的指令填写（当前仅 `ListApps` =
    /// `Vec<AppEntry>` 的 serde JSON）。旧端回执（无此字段）反序列化为 None；
    /// 序列化时 None 不落字段——无载荷回执（重启/切屏等）线形态不变。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<String>,
}

impl HostCommandReport {
    /// 快捷构造（含空 detail 保护：detail 为空时回落 outcome.label()）。
    pub fn new(outcome: HostCommandOutcome, detail: impl Into<String>) -> Self {
        Self::with_code(outcome, detail, 0)
    }

    pub fn with_code(outcome: HostCommandOutcome, detail: impl Into<String>, code: u16) -> Self {
        let detail = detail.into();
        let detail = if detail.trim().is_empty() {
            outcome.label().to_string()
        } else {
            detail
        };
        Self {
            outcome,
            detail,
            code,
            payload: None,
        }
    }
}

/// 主机（被控端）显示模式（M4-E 屏幕显示模式切换，参考向日葵/todesk 远控四项）：
/// 客户端在观看页发起，主机侧用 Windows CCD（SetDisplayConfig）执行切换。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DisplayMode {
    /// 复制：所有显示器镜像同一桌面（需要 ≥2 台显示器）。
    Duplicate,
    /// 仅第二屏幕：只启用第二台显示器（需要 ≥2 台显示器）。
    SecondOnly,
    /// 扩展：各显示器拼接为一个大桌面（默认模式，1 台也可用）。
    Extend,
    /// 仅电脑屏幕：只启用主显示器（内置屏；1 台也可用）。
    PrimaryOnly,
}

impl DisplayMode {
    /// 模式中文标签（UI 直出）。
    pub fn label(self) -> &'static str {
        match self {
            DisplayMode::Duplicate => "复制",
            DisplayMode::SecondOnly => "仅第二屏幕",
            DisplayMode::Extend => "扩展",
            DisplayMode::PrimaryOnly => "仅电脑屏幕",
        }
    }

    /// 一句话用途说明（下拉/状态行 tooltip）。
    pub fn hint(self) -> &'static str {
        match self {
            DisplayMode::Duplicate => "对方所有屏幕显示同一画面",
            DisplayMode::SecondOnly => "只启用对方的第二台显示器",
            DisplayMode::Extend => "对方各屏幕拼接成大桌面",
            DisplayMode::PrimaryOnly => "只启用对方的主显示器（电脑屏幕）",
        }
    }

    /// 全部模式（固定顺序：UI 下拉与协议枚举共用）。
    pub const ALL: [DisplayMode; 4] = [
        DisplayMode::Duplicate,
        DisplayMode::SecondOnly,
        DisplayMode::Extend,
        DisplayMode::PrimaryOnly,
    ];

    /// 该模式所需的最少活动显示器数（1 = 单屏也可用）。
    pub fn required_displays(self) -> u32 {
        match self {
            DisplayMode::Duplicate | DisplayMode::SecondOnly => 2,
            DisplayMode::Extend | DisplayMode::PrimaryOnly => 1,
        }
    }

    /// 返回 None = 可用；Some(理由) = 该模式下不可用（需保持现状或回退）。
    pub fn unavailable_reason(self, active_displays: u32) -> Option<String> {
        if active_displays >= self.required_displays() {
            return None;
        }
        Some(match self {
            DisplayMode::Duplicate => {
                format!("「复制」需要至少 2 台显示器，当前仅 {active_displays} 台")
            }
            DisplayMode::SecondOnly => {
                format!("「仅第二屏幕」需要至少 2 台显示器，当前仅 {active_displays} 台")
            }
            DisplayMode::Extend | DisplayMode::PrimaryOnly => {
                format!("未检测到活动显示器（当前 {active_displays} 台）——请检查主机显示输出或虚拟显示器是否就绪")
            }
        })
    }
}

/// 一台活动显示器的快照（M4-E：主机枚举回报，客户端展示「检测到 N 台显示器」）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayInfo {
    /// 设备/显示器名（EnumDisplayMonitors 友好名）。
    pub name: String,
    /// 水平像素。
    pub width: u32,
    /// 垂直像素。
    pub height: u32,
    /// 是否主显示器。
    pub primary: bool,
}

/// 显示模式切换回执（Host → Client，av_key 加密回传）：
/// `mode` = 切换后生效模式，`detail` 给出人话结论（含拒绝与回退原因）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayReport {
    /// 切换后（或拟切换）的模式。
    pub mode: DisplayMode,
    /// 是否已成功应用该模式；false = 主机拒绝了切换（保持原模式）。
    pub applied: bool,
    /// 人话结论：当前拓扑、拒绝原因、回退说明。
    pub detail: String,
    /// 主机当前活动的显示器列表（供客户端展示与单屏判定）。
    pub displays: Vec<DisplayInfo>,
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
    /// HEVC Main10 Annex-B（R1 HDR v0.7：10bit PQ 编码；仅在对端握手上报
    /// HEVC 能力位后由主机发送——发送门见 session `peer_supports_hevc`）。
    H265 = 2,
}

impl MediaKind {
    /// 线格式 kind 字节 → 枚举（未知编号返回 None）。
    pub fn from_byte(b: u8) -> Option<Self> {
        match b {
            0 => Some(MediaKind::Jpeg),
            1 => Some(MediaKind::H264),
            2 => Some(MediaKind::H265),
            _ => None,
        }
    }

    /// 枚举 → 线格式 kind 字节。
    pub fn to_byte(self) -> u8 {
        self as u8
    }

    /// 人类可读名称（UI/日志）。
    pub fn label(self) -> &'static str {
        match self {
            MediaKind::Jpeg => "JPEG",
            MediaKind::H264 => "H.264",
            MediaKind::H265 => "H.265",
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
    if payload.is_empty() {
        return None;
    }
    let kind = MediaKind::from_byte(payload[0])?;
    Some((kind, &payload[1..]))
}

/// 色彩深度（R1 HDR，协议 v2）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorDepth {
    /// 8bit SDR（现状全链）。
    #[default]
    Sdr8,
    /// 10bit HDR10（PQ 传输函数）。
    Hdr10,
}

/// 色彩空间（R1 HDR，协议 v2）：SDR = sRGB，HDR = BT.2020 色域 + PQ。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorSpace {
    #[default]
    Srgb,
    Bt2020Pq,
}

/// 视频帧元数据（R1 HDR / R6 显示槽位，协议 v2 可选尾随段）：
/// 位深/色彩空间/峰值亮度 + 显示槽位。协商版本 < 2 的端不附加也不解析。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameMeta {
    /// 色彩深度。
    pub color_depth: ColorDepth,
    /// 色彩空间。
    pub color_space: ColorSpace,
    /// 显示槽位（R6 扩展多路同推时的屏序；单屏恒 0）。
    pub display_slot: u8,
    /// 峰值亮度（尼特，HDR mastering display 上限；SDR None）。
    pub max_luminance_nits: Option<u32>,
    /// 复制模式标记（R6 P2 v0.11）：主机「复制」显示模式时置位——客户端
    /// 据此把画面铺满观看窗（镜像显示器语义）。
    /// `serde(default)`：旧端发出的 meta 无此字段 → false（向后兼容）；
    /// 新端收到带此字段的 meta，旧客户端按未知字段忽略（serde 默认行为）。
    #[serde(default)]
    pub mirror: bool,
}

impl Default for FrameMeta {
    fn default() -> Self {
        Self {
            color_depth: ColorDepth::Sdr8,
            color_space: ColorSpace::Srgb,
            display_slot: 0,
            max_luminance_nits: None,
            mirror: false,
        }
    }
}

impl FrameMeta {
    /// SDR 默认元数据（单屏 8bit，现行为的显式描述）。
    pub fn sdr(slot: u8) -> Self {
        Self {
            display_slot: slot,
            ..Self::default()
        }
    }
}

/// 把 FrameMeta 作为尾随段附加到视频载荷（尾注布局，便于从帧尾 O(1) 探测）：
/// `载荷 | meta JSON | HXFM(4) | json_len(2 BE)`。
/// 仅协商版本 ≥ 2 的端调用；旧端载荷保持纯 `tag_payload` 形态。
pub fn append_frame_meta(payload: &[u8], meta: &FrameMeta) -> Vec<u8> {
    let json = serde_json::to_vec(meta).unwrap_or_default();
    let mut out = Vec::with_capacity(payload.len() + FRAME_META_MAGIC.len() + 2 + json.len());
    out.extend_from_slice(payload);
    out.extend_from_slice(&json);
    out.extend_from_slice(&FRAME_META_MAGIC);
    out.extend_from_slice(&(json.len() as u16).to_be_bytes());
    out
}

/// 从视频载荷拆出尾随 FrameMeta：返回 (剥离后的载荷, meta)。
/// 无合法尾随段（旧端载荷/魔数不符/JSON 不可解析）返回 None，载荷原样可用。
pub fn strip_frame_meta(payload: &[u8]) -> Option<(&[u8], FrameMeta)> {
    const TAIL_MIN: usize = FRAME_META_MAGIC.len() + 2; // 魔数 + len
    if payload.len() < TAIL_MIN {
        return None;
    }
    let json_len =
        u16::from_be_bytes([payload[payload.len() - 2], payload[payload.len() - 1]]) as usize;
    if json_len == 0 || payload.len() < TAIL_MIN + json_len {
        return None;
    }
    // 尾注布局：media | json | MAGIC(4) | len(2) —— 魔数固定在 len-6。
    let magic_start = payload.len() - TAIL_MIN;
    if json_len > magic_start || payload[magic_start..magic_start + 4] != FRAME_META_MAGIC {
        return None;
    }
    let json = &payload[magic_start - json_len..magic_start];
    let media = &payload[..magic_start - json_len];
    let meta: FrameMeta = serde_json::from_slice(json).ok()?;
    Some((media, meta))
}
