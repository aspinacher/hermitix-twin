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
        /// 稳定错误码（u16，高 4 位为域；R-18）：0 = 旧端未携带 / 未细分。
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
    /// 序列化互转由协议层单测保证。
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
// 注意：不再派生 `Copy`——REKEY 请求要携带载荷（十六进制串 ✓），`Copy` 与之冲突。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostCommand {
    /// 立即重启被控端（主机执行 `ExitWindowsEx(EWX_REBOOT|EWX_FORCE)`，
    /// 失败回落 `shutdown /r /t 0`；进程退出即在途会话自然终止）。
    Reboot,
    /// 切换主机采集的显示器（v0.14.0 R1 客户端多屏选择）。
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
    /// 载荷 = REKEY 规范字节（44 字节）的**十六进制**形式 ✓（传输层的
    /// `RekeyPayload` 是唯一真相 ✓，这里只搬运字符串 ✓）。
    ///
    /// 收到后主机校验：目标纪元必须**递增** ✓ → 回 `RekeyAck` → 双方在
    /// `switch_at_seq` 处同时切换密钥与纪元（旧钥保留 60 s 处理乱序包 ✓）。
    Rekey {
        /// REKEY 载荷（十六进制，88 字符 ✓）。
        payload_hex: String,
    },
    /// 协议 §10「密钥轮换」**确认**（客户端 → 主机，控制通道 C0 ✓）。
    ///
    /// 为什么放在 HostCommand 里 ✓：C0 是**双向**请求/响应通道 ✓（协议 §3 表 ✓）
    /// ——**主机也可发起轮换** ✓（§10「发起方…对方确认」是角色对称的 ✓）→
    /// 此时确认由**客户端**回给**主机** ✓ → 需要一条 client → host 的载荷通道 ✓。
    /// 本变体即该通道 ✓（与 `Rekey` 同一方向 ✓ → 同一解析器 ✓）。
    RekeyAck {
        /// 确认载荷（对端新 ephemeral 公钥 + 切换点 ✓）。
        ack: RekeyAck,
    },
    /// **会话关闭**通知（客户端 → 主机，控制通道 C0 ✓）。
    ///
    /// 用途 ✓：客户端**主动结束**会话时告知主机 ✓ → 主机**立即**释放该会话
    /// （路由 ✓ / 队列 ✓ / 线程 ✓）并把设备页的「已连接」撤掉 ✓，
    /// 而不必等存活超时（8 s ✓）——避免设备页在客户端已走后仍显示「已连接」✓。
    ///
    /// 语义边界 ✓：这是**尽力而为**的通知 ✓（UDP 可能丢 ✓）→ 主机仍保留
    /// 存活超时兜底 ✓（崩溃/断网场景 ✓ 仍能回收 ✓）。
    SessionClose {
        /// 关闭原因（人话可读 ✓，供主机日志与状态栏 ✓）。
        reason: String,
    },
}

/// 协议 §10「密钥轮换」确认（主机 → 客户端，控制通道 C0）。
///
/// 回执携带**响应方**的新 ephemeral 公钥与切换点 ✓——发起方据此派生双方共享的
/// 新会话密钥 ✓（双方的新密钥由同一个 DH 得出 ✓，无需各自上传）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RekeyAck {
    /// 响应方的新 ephemeral 公钥（32 字节）。
    pub new_pub: [u8; 32],
    /// 切换点：该序号及之后的包用**新密钥** ✓。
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
            // R-17：标签必须与**指令种类**无关——此前 Accepted 固定写「主机正在重启」，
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
    /// 稳定错误码（u16，高 4 位为域；R-18）：0 = 未细分 / 成功受理。
    /// 拒绝类回执应带上权威码（如 `PERMISSION_DENIED` 0xA002），供跨版本对齐。
    #[serde(default)]
    pub code: u16,
}

impl HostCommandReport {
    /// 快捷构造（含空 detail 保护：detail 为空时回落 outcome.label()）。
    pub fn new(outcome: HostCommandOutcome, detail: impl Into<String>) -> Self {
        Self::with_code(outcome, detail, 0)
    }

    /// 带稳定错误码的回执（R-18）：拒绝类回执带上权威码（如 `PERMISSION_DENIED`）。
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

    /// 单屏场景下的可执行性判定（纯函数，单测覆盖；UI 与主机侧共用同一判据）。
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
            DisplayMode::Extend | DisplayMode::PrimaryOnly => unreachable!("单屏可用模式"),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::consts::{negotiate_version, PROTOCOL_VERSION, PROTOCOL_VERSION_LEGACY};

    /// 正例（协议 §10）：REKEY 控制消息的 JSON 往返（控制通道是 JSON 通道 ✓）。
    #[test]
    fn rekey_control_messages_roundtrip_json() {
        let cmd = HostCommand::Rekey {
            payload_hex: "00".repeat(44),
        };
        let json = serde_json::to_string(&cmd).expect("序列化");
        let back: HostCommand = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(back, cmd, "REKEY 请求必须原样往返");

        let ack = RekeyAck {
            new_pub: [5u8; 32],
            switch_at_seq: 987_654,
        };
        let json = serde_json::to_string(&ack).expect("序列化");
        let back: RekeyAck = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(back, ack, "REKEY 确认必须原样往返");
    }

    /// 反例：载荷字段缺失/类型不对 → 反序列化失败（**不得**默认接受 ✓）。
    #[test]
    fn rekey_control_messages_reject_bad_payload() {
        assert!(serde_json::from_str::<HostCommand>(r#"{"rekey":{}}"#).is_err());
        // 未知变体 → 拒绝（**不得**默认接受未知控制消息 ✓）。
        assert!(serde_json::from_str::<HostCommand>(r#"{"unknown_cmd":1}"#).is_err());
        assert!(serde_json::from_str::<RekeyAck>(r#"{"new_pub":[1,2,3]}"#).is_err());
    }
    /// 修饰键状态机（D3）：入集、重复幂等、分离清除、失焦清空、快照时序。
    #[test]
    fn mod_state_tracks_and_snapshots_modifiers() {
        let mut st = ModState::new();
        assert!(st.snapshot().is_empty());
        // 非修饰键按下不改变集合（快照即空修饰组合）
        assert_eq!(st.press("a"), Mods::default());
        // ctrl 后 shift 入集
        assert_eq!(st.press("ctrl"), Mods::CTRL);
        assert_eq!(st.press("shift"), Mods::CTRL.union(Mods::SHIFT));
        // 重复键入幂等
        assert_eq!(st.press("ctrl"), Mods::CTRL.union(Mods::SHIFT));
        // 松开单个修饰只清该位
        assert_eq!(st.release("ctrl"), Mods::SHIFT);
        // 非修饰键松开无副作用
        assert_eq!(st.release("a"), Mods::SHIFT);
        // 非修饰键名不识别为修饰
        assert_eq!(modifier_for_key("enter"), None);
        assert_eq!(modifier_for_key("KeyA"), None);
        assert_eq!(modifier_for_key("win"), Some(Mods::WIN));
        // 失焦清空防粘滞
        st.press("ctrl");
        st.clear();
        assert!(st.snapshot().is_empty());
    }

    /// Chord 序列化往返：修饰位、裸修饰（key=None）、Tap 相位无损。
    #[test]
    fn chord_roundtrip() {
        let ev = InputEvent::Chord {
            mods: Mods::CTRL.union(Mods::ALT),
            key: Some("KeyF1".into()),
            phase: Phase::Tap,
        };
        let json = serde_json::to_string(&ev).unwrap();
        let back: InputEvent = serde_json::from_str(&json).unwrap();
        assert_eq!(back, ev);
        // 裸修饰事件（key=None，持/放）
        let bare = InputEvent::Chord {
            mods: Mods::SHIFT,
            key: None,
            phase: Phase::Down,
        };
        let back: InputEvent =
            serde_json::from_str(&serde_json::to_string(&bare).unwrap()).unwrap();
        assert_eq!(back, bare);
    }

    /// Key ≡ Chord 等价转换（D1）：既有 Key 事件可无损映射为空修饰 Chord。
    #[test]
    fn key_chord_equivalence() {
        for (key, down) in [("a", true), ("F5", false), ("kp_1", true)] {
            let k = InputEvent::Key {
                key: key.into(),
                down,
            };
            let c = InputEvent::chord_from_key(key, down);
            match (&k, &c) {
                (
                    InputEvent::Key { key: k1, down: d1 },
                    InputEvent::Chord {
                        mods,
                        key: k2,
                        phase,
                    },
                ) => {
                    assert_eq!(k1, k2.as_deref().unwrap());
                    assert!(mods.is_empty());
                    assert_eq!(*d1, *phase == Phase::Down);
                }
                _ => panic!("形态不符"),
            }
        }
    }

    /// 正例 + 反例：Nack 的**错误码字段向后兼容**（R-18）。
    #[test]
    fn nack_code_field_is_backward_compatible() {
        let ev = InputEvent::Nack {
            seq: 7,
            reason: "无权限".into(),
            code: 0xA002,
        };
        let json = serde_json::to_string(&ev).unwrap();
        assert!(json.contains("40962"), "载荷应带稳定错误码：{json}");
        // 旧端载荷（无 code 字段）→ 反序列化为 0（未细分），不得解析失败。
        let legacy: InputEvent =
            serde_json::from_str(r#"{"Nack":{"seq":7,"reason":"旧端"}}"#).expect("旧载荷应可解析");
        assert_eq!(
            legacy,
            InputEvent::Nack {
                seq: 7,
                reason: "旧端".into(),
                code: 0,
            }
        );
    }

    /// 正例：主机指令回执携带稳定错误码（R-18）。
    #[test]
    fn host_command_report_carries_code() {
        let report =
            HostCommandReport::with_code(HostCommandOutcome::Unsupported, "未获授管理权限", 0xA002);
        let json = serde_json::to_string(&report).unwrap();
        assert!(json.contains("40962"), "回执应带码：{json}");
        let back: HostCommandReport = serde_json::from_str(&json).unwrap();
        assert_eq!(back.code, 0xA002);
        // 旧端载荷（无 code 字段）→ 0。
        let legacy: HostCommandReport =
            serde_json::from_str(r#"{"outcome":"unsupported","detail":"旧端"}"#)
                .expect("旧回执应可解析");
        assert_eq!(legacy.code, 0);
    }
    /// Touch 事件序列化往返（R3）：指 id、相位、归一化坐标、压感。
    #[test]
    fn touch_roundtrip() {
        let ev = InputEvent::Touch {
            id: 2,
            phase: TouchPhase::Move,
            nx: 0.5,
            ny: 0.25,
            pressure: 0.75,
        };
        let back: InputEvent = serde_json::from_str(&serde_json::to_string(&ev).unwrap()).unwrap();
        assert_eq!(back, ev);
    }

    /// 旧端兼容：反序列化旧 JSON 仍成功（新变体不破坏旧变体）。
    #[test]
    fn legacy_variants_still_deserialize() {
        let ev: InputEvent = serde_json::from_str(r#"{"Key":{"key":"a","down":true}}"#).unwrap();
        assert_eq!(
            ev,
            InputEvent::Key {
                key: "a".into(),
                down: true
            }
        );
    }

    /// 修饰位掩码：并/差/包含与按下-释放顺序（CTRL→ALT→SHIFT→WIN）。
    #[test]
    fn mods_bitops_and_sequence() {
        let m = Mods::CTRL.union(Mods::WIN).union(Mods::SHIFT);
        assert!(m.contains(Mods::WIN) && m.contains(Mods::CTRL) && !m.contains(Mods::ALT));
        let seq: Vec<Mods> = m.press_sequence().collect();
        assert_eq!(seq, vec![Mods::CTRL, Mods::SHIFT, Mods::WIN]);
        let rel: Vec<Mods> = m.release_sequence().collect();
        assert_eq!(rel, vec![Mods::WIN, Mods::SHIFT, Mods::CTRL]);
        assert_eq!(m.difference(Mods::WIN), Mods::CTRL.union(Mods::SHIFT));
        assert_eq!(Mods::CTRL.label(), "Ctrl");
        assert_eq!(Mods::default().label(), "无");
    }

    /// FrameMeta 尾随段附加/剥离往返，且剥离后 unpack_payload 语义不变。
    #[test]
    fn frame_meta_append_strip_roundtrip() {
        let hdr = [1u8, 2, 3, 4];
        let payload = tag_payload(MediaKind::H264, &hdr);
        let meta = FrameMeta {
            color_depth: ColorDepth::Hdr10,
            color_space: ColorSpace::Bt2020Pq,
            display_slot: 1,
            max_luminance_nits: Some(1000),
            mirror: false,
        };
        let with_meta = append_frame_meta(&payload, &meta);
        let (stripped, got) = strip_frame_meta(&with_meta).unwrap();
        assert_eq!(stripped, payload);
        assert_eq!(got, meta);
        let (kind, data) = unpack_payload(stripped).unwrap();
        assert_eq!(kind, MediaKind::H264);
        assert_eq!(data, hdr);
    }

    /// R6 P2（v0.11）：mirror 标记随 meta 往返；**旧端 JSON 无 mirror
    /// 字段时按 serde(default) 解析为 false**——新客户端连旧主机不收铺满。
    #[test]
    fn frame_meta_mirror_roundtrip_and_legacy_default() {
        let payload = tag_payload(MediaKind::H264, b"frame");
        let meta = FrameMeta {
            mirror: true,
            ..FrameMeta::default()
        };
        let with_meta = append_frame_meta(&payload, &meta);
        let (stripped, got) = strip_frame_meta(&with_meta).unwrap();
        assert_eq!(stripped, payload);
        assert!(got.mirror, "复制模式标记必须随帧到达");
        // 旧端 meta（v0.11 前的四字段 JSON）：反序列化得 mirror=false。
        let legacy = r#"{"color_depth":"sdr8","color_space":"srgb","display_slot":0,"max_luminance_nits":null}"#;
        let got: FrameMeta = serde_json::from_str(legacy).unwrap();
        assert!(!got.mirror, "旧端 meta 缺字段 → 默认 false（不误铺满）");
    }

    /// 无尾随段/坏尾随段 → strip 返回 None（旧端载荷原样可用）。
    #[test]
    fn frame_meta_strip_rejects_invalid() {
        let payload = tag_payload(MediaKind::Jpeg, b"jpeg");
        assert!(strip_frame_meta(&payload).is_none());
        // 坏 JSON（尾注布局：json 在前，魔数 + len 收尾）
        let mut bad = payload.clone();
        bad.extend_from_slice(b"{}");
        bad.extend_from_slice(&FRAME_META_MAGIC);
        bad.extend_from_slice(&2u16.to_be_bytes());
        assert!(strip_frame_meta(&bad).is_none());
        // json_len = 0
        let mut zero = payload.clone();
        zero.extend_from_slice(&FRAME_META_MAGIC);
        zero.extend_from_slice(&0u16.to_be_bytes());
        assert!(strip_frame_meta(&zero).is_none());
    }

    /// R1 HDR（v0.7）：H265 kind 字节编号 2（只追加不改既有编号），线格式
    /// 往返一致；未知编号（3+）仍返回 None（旧客户端收 H265 帧时跳过不崩）。
    #[test]
    fn media_kind_h265_line_format() {
        assert_eq!(MediaKind::H265.to_byte(), 2);
        assert_eq!(MediaKind::from_byte(2), Some(MediaKind::H265));
        assert_eq!(MediaKind::from_byte(2).unwrap().label(), "H.265");
        let payload = tag_payload(MediaKind::H265, b"hevc-stream");
        assert_eq!(payload[0], 2);
        let (kind, data) = unpack_payload(&payload).unwrap();
        assert_eq!(kind, MediaKind::H265);
        assert_eq!(data, b"hevc-stream");
        assert_eq!(MediaKind::from_byte(3), None);
    }

    /// 版本协商：取小、0 视为无效回落 LEGACY、高版本按本端能力降级。
    #[test]
    fn version_negotiation() {
        assert_eq!(
            negotiate_version(PROTOCOL_VERSION, PROTOCOL_VERSION),
            PROTOCOL_VERSION
        );
        assert_eq!(
            negotiate_version(PROTOCOL_VERSION, PROTOCOL_VERSION_LEGACY),
            PROTOCOL_VERSION_LEGACY
        );
        assert_eq!(
            negotiate_version(PROTOCOL_VERSION, 0),
            PROTOCOL_VERSION_LEGACY
        );
        assert_eq!(negotiate_version(PROTOCOL_VERSION, 9), PROTOCOL_VERSION);
        assert_eq!(
            negotiate_version(PROTOCOL_VERSION_LEGACY, PROTOCOL_VERSION),
            PROTOCOL_VERSION_LEGACY
        );
    }
}
