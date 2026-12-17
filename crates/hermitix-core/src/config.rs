//! 本地配置：设备名、端口、角色、画质偏好。

use crate::cipher_policy::CipherChoice;
use crate::coupled_params::{sync_coupled_params, SyncReport, SyncSource};
use crate::display_profile::{ClientDisplay, HostDisplay};
use crate::keybinding::{migrate_legacy_keymap, KeyBinding};
use crate::port_policy::PortMode;
use crate::{Result, RoleMode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// 授权记录数量上限（M4-D）：防配置无限膨胀，超出丢弃最旧一条。
/// 静态主机（F-DIS-003）数量上限：防配置无限膨胀；跨网段手工维护场景
/// 十几台已远超实际需要。超出后新添加被拒绝并报错（不静默丢弃旧条目——
/// 与授权记录「丢最旧」不同，静态主机是用户显式录入的数据）。
pub const STATIC_HOSTS_MAX: usize = 16;

/// 配对码自动轮换周期默认值（秒）。用户裁决（2026-12-17）：默认 10 分钟——
/// 正常输码流程体验与暴露窗口平衡；10..=3600 可配置（clamp 归一）。
pub const PIN_REFRESH_DEFAULT_SECS: u64 = 600;

/// （仅手动刷新，合法档位）；10..=3600 秒透传（下限防“每码一换”把
/// 对端输入变成竞速，上限防“形同不轮换”）；其余值（含 1..9 与越界值）
/// 回落默认 600——手改配置文件写入的野值不得把轮变换成没锁的门。
pub fn clamp_pin_refresh_secs(secs: u64) -> u64 {
    match secs {
        0 => 0,
        s if (10..=3600).contains(&s) => s,
        _ => PIN_REFRESH_DEFAULT_SECS,
    }
}

/// 静态主机（F-DIS-003，v0.8.x）：用户在设置页手工登记的跨网段主机。
/// mDNS 发现不可用（不同子网 / AP 隔离 / 对端经 Tailscale 等隧道接入）
/// 时的兜底连接入口——自动发现仍是第一路径，本表只增补不替代。
/// 地址不区分发现来源直接进「远程协助他人」下拉，握手与互信链路
/// 与发现主机完全同构（信任判定恒按长期公钥，与地址无关）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaticHost {
    /// 展示名称（添加时缺省 = 地址本身）。
    pub name: String,
    /// 主机地址（IP 或域名，不含端口）。
    pub addr: String,
    /// 握手端口（1–65535；添加时缺省 = 协议默认端口 48010）。
    pub port: u16,
}

/// 主机视频采集后端。GPU 失败时运行时始终可回退 CPU 主动抓屏。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CaptureBackend {
    /// 可靠基线：CPU 主动采集 + CPU 图像转换/渲染。
    #[default]
    Cpu,
    /// 指定显卡执行 DXGI 采集/转换；初始化或持续产帧失败自动回退 CPU。
    Gpu,
}

/// 主机视频编码器选择（R4）：
/// - `Auto`：能力探测——MF H.264（含硬件）优先，不可用回退 JPEG 软编（现状默认链）。
/// - `H264Hw`：强制 MF H.264 硬编；不可用时上层提示一次并回落 JPEG。
/// - `JpegSw`：强制 JPEG 软编（逐帧独立、无 GOP；兼容性最好，码率最高）。
///   该档位主机侧固定走 CPU(GDI)+JPEG 全软链——GPU 管线（DXGI+VP+MF H.264）不适用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum VideoEncoderChoice {
    #[default]
    Auto,
    H264Hw,
    JpegSw,
}

/// 客户端视频解码器选择（R4），作用于收到的 H.264 流（JPEG 载荷恒走软解）：
/// - `Auto`：MF H.264 硬解优先，不可用走显式报错路径（现状默认）。
/// - `H264Hw`：强制 MF 硬解；不可用时解码器显式报错并提示改回「自动」。
/// - `Jpeg`：仅 JPEG 软解；收到 H.264 流时显式报错并提示调整配置或主机编码。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum VideoDecoderChoice {
    #[default]
    Auto,
    H264Hw,
    Jpeg,
}

/// 主机推流显示模式（R6 P1，v0.6）——**应用内推流语义**，不切换被控端
/// 系统显示拓扑（SetDisplayConfig/ChangeDisplaySettingsEx 路线已否决：
/// 改用户系统拓扑风险不可逆、需重排桌面图标，超出产品边界）：
/// - `PrimaryOnly`（仅电脑屏幕）：恒推主显示器；「采集显示器」选择被忽略。
/// - `SecondaryOnly`（仅第二屏）：推「采集显示器」所选屏（`capture_monitor=k`，
///   现有单屏采集路径 + 模式显式登记）；k=0 时运行时回退主屏并提示。
/// - `Mirror`（复制，R6 P2 v0.11）：采集主屏 + FrameMeta 标记 mirror 语义，
///   客户端把画面铺满观看窗（模拟「镜像显示器」观感；不改被控端系统拓扑）。
///
/// 扩展多路同推属 R6 P3（方案 3.6 分期），届时追加枚举变体。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ScreenMode {
    #[default]
    PrimaryOnly,
    SecondaryOnly,
    Mirror,
}

/// 主题三态（P10 v3，规范 UI-moonlight-style §1.2/§3.4）：浅色（默认）/ 深色 /
/// 跟随系统。色板数据与运行时物化见 `hermitix-twin/src/theme.rs`（WCAG AA 校准）。
///
/// **serde 别名迁移**：旧色族值 saas/mobile/commerce/brand 是 v2 前「色相族」
/// 语义（一期已忽略其值），现全部别名到 Auto —— 旧配置可直接加载，下次保存
/// 归一为新三态字面量；未知值仍按 serde 默认报缺省（Config::load 兜底）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    /// 浅色板：柔和暖白低眩光（规范 §1.1）——用户裁决默认（2026-12-17）。
    #[default]
    Light,
    /// 深色板：Moonlight v2 值保留（规范 §1，F4 实测紫罗兰系）。
    Dark,
    /// 跟随系统：Windows 读 Personalize/AppsUseLightTheme（0=暗）；
    /// 读取失败/非 Windows 回落 Light（探测实现见 hermitix-twin theme.rs）。
    #[serde(alias = "saas", alias = "mobile", alias = "commerce", alias = "brand")]
    Auto,
}

/// 应用配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub device_name: String,
    pub port: u16,
    pub role: RoleMode,
    pub fps: u32,
    pub jpeg_quality: u8,
    /// 音频通道开关（Host 采集系统混音 / Client 播放）。
    #[serde(default = "default_audio_enabled")]
    pub audio_enabled: bool,
    /// 播放音量（线性 0.0–1.0，超出钳位）。
    #[serde(default = "default_audio_volume")]
    pub audio_volume: f32,
    /// 客户端自动发现局域网主机（每 3 秒）。
    #[serde(default = "default_auto_discover")]
    pub auto_discover: bool,
    /// 首页设备列表视图（P10 v2.1，规范 UI-moonlight-style §3.1）：true = 平铺
    /// （HostTile 卡网格，默认）；false = 列表（行式：状态点+名称+地址+入口）。
    /// 旧配置缺此字段按 serde 默认回平铺；切换入口 = 首页页头右侧分段（twin；
    /// 壳端各用本地持久机制，语义一致）。
    #[serde(default = "default_device_list_tile")]
    pub device_list_tile: bool,
    /// 单实例模式：重复启动时聚焦已开窗口并退出新进程（设置页可关，便于测试多开）。
    #[serde(default = "default_single_instance")]
    pub single_instance: bool,
    /// 主机批准模式（移除 PIN 的核心）：开启后陌生设备连接走「主机批准」（待批准清单）而非 PIN，
    /// 客户端随之放行空 PIN（进主机批准、无需配对码）。
    /// 默认 **true**（2026-12-17 用户裁决：主机审批列表为默认路径）；旧配置缺此字段
    /// 亦按 serde 默认读 true；显式 false = PIN 回落流程原样保留。
    /// 注意：审批路由仅对 PIN 为空的主机生效（见 session handshake_responder）——
    /// 仍显示 PIN 的主机保持 PIN 配对流程。
    #[serde(default = "default_approval_mode")]
    pub approval_mode: bool,
    /// 审批模式 UI 勾选态（阶段2b 遗留②修复）：配对码卡「审批模式」复选框的持久化。
    /// true = 用户显式勾选（审批模式意图）——重启后预勾恢复，start_host 直接走空
    /// 配对码（审批列表模式）；false = PIN 流程（默认）。旧配置缺此字段经 serde
    /// 默认读 false（= 修复前行为，保持 PIN 流程）。与 `approval_mode`（session 层
    /// 审批路由开关，默认 true）分工：彼字段只决定「主机 PIN 为空时陌生设备走哪条
    /// 路」，本字段决定「主机 PIN 是否为空」（twin 配对码卡复选框消费）。
    #[serde(default)]
    pub approval_mode_ui: bool,
    /// 客户端音频起播缓冲（毫秒，10 的倍数；容量=4×）。默认 30ms（3 帧）。
    #[serde(default = "default_jitter_ms")]
    pub jitter_ms: u32,
    /// 视频采集后端，默认 CPU 兼容路径。
    #[serde(default)]
    pub capture_backend: CaptureBackend,
    /// DXGI 显卡索引；仅在 GPU 后端启用时使用。
    #[serde(default)]
    pub gpu_adapter: u32,
    /// 捕获的显示器索引（`hermitix_capture::enumerate_monitors` 枚举序；
    /// 0 = 第一块，通常为主显示器）。主机推流源，越界时运行时回退第一块。
    #[serde(default)]
    pub capture_monitor: u32,
    /// 采集来源：空 = 整屏（当前输入桌面，默认）；非空 = 只推标题含该关键字的窗口。
    /// 窗口不存在时采集侧落回整屏并告警。
    #[serde(default)]
    pub capture_window: String,
    /// 低带宽场景仍可在设置页显式选择。
    #[serde(default = "default_stream_width")]
    pub stream_width: u32,
    /// 输出高度；0 表示按宽度等比缩放，非 0 时输出精确宽×高。
    #[serde(default)]
    pub stream_height: u32,
    /// H.264 码率（kbps）；0 表示按分辨率与画质自动估算。
    #[serde(default)]
    pub bitrate_kbps: u32,
    /// 无重传链路上最稳但码率偏高），1 = 约 1 秒一个关键帧（默认，
    /// 1080p 下省约三成码率；丢包劣化最多持续 1 秒），2 = 约 2 秒。
    /// 实际帧数 = 秒 × fps（见 runtime::keyframe_interval_frames）。
    /// JPEG 回退逐帧独立编码，此设置不生效。
    #[serde(default = "default_keyframe_secs")]
    pub keyframe_secs: u32,
    /// 关闭主窗口时隐藏到任务栏而非退出；菜单「退出」始终真正退出。
    #[serde(default = "default_minimize_on_close")]
    pub minimize_on_close: bool,
    /// 最小化形态：true = 隐藏窗口并驻留通知区域托盘图标（左键恢复/右键菜单），
    /// false = 普通最小化到任务栏。仅在 minimize_on_close 生效时有意义。
    #[serde(default = "default_minimize_to_tray")]
    pub minimize_to_tray: bool,
    /// 日志面板展开高度（像素）：拖动主窗口底部分隔条手工调整后持久化于此，
    /// 下次展开按该高度恢复。范围 180–640，越界由 UI 钳制。
    #[serde(default = "default_log_panel_height")]
    pub log_panel_height: u32,
    /// 日志区域可见性：false = 完全隐藏（默认；☰ 菜单「显示日志区域」打开），
    /// true = 显示底部状态栏 + 可拖拽高度的日志面板（☰ 菜单「隐藏日志区域」收起）。
    #[serde(default = "default_log_area_visible")]
    pub log_area_visible: bool,
    #[serde(default)]
    pub window_width: u32,
    #[serde(default)]
    pub window_height: u32,
    /// 客户端按键映射（按键映射 P3，方案 §4.4 结构化模型）：
    /// 组合 → 组合绑定表（含裸修饰特例）。旧 `keymap`（BTreeMap 单键改名）
    /// 读取时自动升级进本表（`migrate_legacy_keymap`，坏行跳过并计数）。
    /// 存储只存结构化（Q4）；「高级文本」仅导入导出视图。
    #[serde(default)]
    pub keybindings: Vec<KeyBinding>,
    /// `migrate_legacy_keymap` 升级进 `keybindings` 后清空。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub keymap: BTreeMap<String, String>,
    /// 合法范围 0 或 1..=525600（1 分钟 ~ 1 年），其余值由 `clamp_update_interval_min`
    /// 钳制——最短间隔 1 分钟（用户规格下限）。
    #[serde(default = "default_update_interval_min")]
    pub update_interval_min: u32,
    /// 发现新版本后自动下载（仍需用户确认重启应用；`auto_apply` 打开时全自动）。
    #[serde(default)]
    pub auto_download: bool,
    /// 用户点击「应用并重启」，无需人工介入；失败仍走重试/回滚链路并写更新日志。
    #[serde(default)]
    pub auto_apply: bool,
    /// 更新通道：stable / beta（beta 制品线尚未开放，仅预留）。
    #[serde(default = "default_update_channel")]
    pub update_channel: String,
    /// 上次成功检查更新的 Unix  epoch 秒（0 = 从未检查；启动据此判定周期是否到期）。
    #[serde(default)]
    pub last_update_check: u64,
    ///
    /// 正确存储在 `client_display.window_mode`（设计文档 §4.3 的类型化字段）。
    /// 本字段仅用于一次性迁移：`Config::load` 读到旧配置里的它时写入 window_mode，
    /// `skip_serializing` 保证此后保存**不再写回**这个键（消除重复存储）。
    #[serde(default, skip_serializing)]
    pub immersive_on_connect: Option<String>,
    /// 已授权登录的目标设备列表（M4-D）：凭证校验通过后写入。
    /// 显式选定某主题时，亮暗仍跟随系统、仅切换色相。
    #[serde(default)]
    pub theme: ThemeChoice,
    /// 主机页「↑ fps·Mbps·片/s」与观看页「↓ fps·Mbps·丢帧·音频水位」两处
    /// 统计 Label 的显隐总开关。默认隐藏（UI 规范 v2 §3.2：干净视频优先，
    /// 统计为性能覆盖开关项）；开启后两处统计显示，数据仍照常
    /// 统计（只影响展示，不影响推流/解码行为）。沉浸态本就整体隐藏观看页
    /// 标题行（含统计），不受本字段影响。
    #[serde(default = "default_show_stats")]
    pub show_stats: bool,
    /// 主机推流会话期间保持被控端屏幕常亮（R5，v0.6）：会话开始申请
    /// ES_CONTINUOUS|ES_SYSTEM_REQUIRED|ES_DISPLAY_REQUIRED 并由专用线程
    /// 30s 续期，会话结束恢复原电源策略。默认开——锁屏会令 DXGI 桌面复制
    /// 失效（黑屏），既是体验问题也是功能事故；关闭则完全尊重本机电源策略。
    #[serde(default = "default_keep_display_awake")]
    pub keep_display_awake: bool,
    /// 主机视频编码器选择（R4，v0.6）：默认 Auto=现探测-回退链。
    /// 选择语义见 `VideoEncoderChoice`；强制档不可用时的回落与提示由运行时负责。
    #[serde(default)]
    pub video_encoder: VideoEncoderChoice,
    /// 客户端视频解码器选择（R4，v0.6）：默认 Auto=按收到的 MediaKind 自动选。
    /// 选择语义见 `VideoDecoderChoice`。
    #[serde(default)]
    pub video_decoder: VideoDecoderChoice,
    /// 主机推流显示模式（R6 P1，v0.6）：应用内推流语义，默认仅电脑屏幕。
    /// 选择语义见 `ScreenMode`；「仅第二屏」复用 `capture_monitor` 指定目标屏。
    #[serde(default)]
    pub screen_mode: ScreenMode,
    /// 界面语言（R2 P1，v0.6）：语言代码（"zh-CN"/"en"）。
    /// 词条加载链见 hermitix-twin i18n 模块——内嵌 zh-CN 权威表为缺省，
    /// 应用目录 `locales/{code}.json` 存在时按键覆盖（社区翻译入口）。
    #[serde(default = "default_language")]
    pub language: String,
    /// 静态主机（F-DIS-003）：设置页手工登记的跨网段主机列表。
    /// 旧配置 JSON 缺字段经 serde default 补空列表，无需迁移。
    #[serde(default)]
    pub static_hosts: Vec<StaticHost>,
    /// R3 一键重启（可配置选项，默认关）：开启后客户端观看页出现「重启主机」
    /// 按钮（破坏性动作，仍需二次确认对话框）；关闭则入口不出现。
    /// 「无人值守·开机自启」（R3 第二项）为独立开关，见 auto_boot_start。
    #[serde(default)]
    pub allow_reboot_host: bool,
    /// R3 无人值守·开机自启（可配置选项，默认关）：被控机重启后自动登录到
    /// Windows 桌面 + 应用自起并恢复共享。Windows 自动登录的账户口令以明文
    /// blob 写 LSA Secret（同机特权程序可提取）——开启前设置页界面强告知；
    /// 口令不写本配置文件/日志/manifest/备份。
    #[serde(default)]
    pub auto_boot_start: bool,
    /// 自动更换配对码（旧码对新连接立即失效；在途会话不受影响）。
    /// 0 = 不自动轮换（仅「刷新配对码」手动换）；合法范围 10..=3600，
    /// 野值由 `clamp_pin_refresh_secs` 回落默认 600。旧配置缺字段 = 600
    #[serde(default = "default_pin_refresh_secs")]
    pub pin_refresh_secs: u64,
    ///
    /// **按方向独立**：本字段只影响「本机作为服务端推流时」的行为，
    /// 与 `client_display` 完全隔离。`RoleMode::Dual`（默认）下同一进程
    /// 可同时推流与观看，两套参数互不覆盖。
    #[serde(default)]
    pub host_display: HostDisplay,
    ///
    /// **按方向独立**：本字段只影响「本机作为客户端观看时」的行为。
    /// 客户端可多选屏幕（`ScreenSelection::Multiple`），服务端恒单屏。
    #[serde(default)]
    pub client_display: ClientDisplay,
    ///
    /// `Auto` 从 `port` 起找第一个空闲端口；退避后的**实际**端口由
    /// `Runtime::host_actual_port()` 暴露（运行时值，不落盘），并通过 mDNS
    /// 重新广播——已互信客户端据此自动更新地址，**无需重新配对**。
    #[serde(default)]
    pub port_mode: PortMode,
    ///
    /// 强制档只在**对端也支持**时生效；无共同算法则拒绝连接，
    /// **绝不降级到明文**（加密是安全边界）。
    #[serde(default)]
    pub cipher_choice: CipherChoice,
    /// 按键泄漏到主机桌面。仅作「下次会话是否启用」的默认值——钩子安装
    /// 在会话建立时进行，失败会明确告知而不静默。
    #[serde(default)]
    pub game_mode: bool,
    /// 游戏模式退出组合键（可自定义，如 "ctrl+alt+shift+q"）。
    ///
    /// 空 = 用模块默认值。解析规则见 `hermitix_twin::game_mode::parse_exit_combo`
    /// （至少一个修饰键 + 恰好一个主键，且不接受 Win 修饰）。
    #[serde(default)]
    pub game_exit_combo: String,
    /// auto / zako / mtt。解析规则见
    /// `hermitix_twin::vdd_backend::VddBackendKind::parse`。
    ///
    /// **重要边界**：只有 ZakoVDD 能提供锁屏画面（命名共享纹理读帧，
    /// 与桌面锁定无关）；MttVDD 走 DXGI 桌面复制，锁屏下抓不到。
    /// 因此选了 mtt 时锁屏捕获会退回普通路径（黑屏/无输出），
    /// 这不是 bug 而是该驱动的固有能力边界。
    #[serde(default)]
    pub vdd_backend: String,
}

/// screen_mode 字段，但 `capture_monitor>0` 意味着用户当时就在推副屏——
/// 升级后保持该行为（推断为「仅第二屏」），否则默认 PrimaryOnly 会静默
/// 改推主屏。显式写过 screen_mode 的配置一律尊重显式值（`legacy` = false）。
fn migrate_screen_mode(cfg: &mut Config, legacy: bool) {
    if legacy && cfg.capture_monitor > 0 {
        cfg.screen_mode = ScreenMode::SecondaryOnly;
    }
}

/// 旧 `keymap` → 结构化 `keybindings` 升级（D5，load 时自动执行）：
/// 迁移成功的条目并入新表、坏行计入跳过数；迁移后旧字段清空（下次 save
/// 不再回写）。跳过数>0 时返回计数（调用方/上层按需写日志；core 不持日志依赖）。
fn migrate_legacy_keybindings(cfg: &mut Config) -> usize {
    if cfg.keymap.is_empty() {
        return 0;
    }
    let (migrated, skipped) = migrate_legacy_keymap(&cfg.keymap);
    cfg.keybindings.extend(migrated);
    cfg.keymap.clear();
    skipped
}

/// approval_mode 默认：true（2026-12-17 用户裁决：主机审批列表为默认路径）。
/// 旧配置缺字段经 serde 默认亦读 true；显式 false = PIN 回落流程原样保留。
fn default_approval_mode() -> bool {
    true
}

fn default_audio_enabled() -> bool {
    true
}
fn default_audio_volume() -> f32 {
    0.8
}
fn default_auto_discover() -> bool {
    true
}
fn default_device_list_tile() -> bool {
    true
}
fn default_single_instance() -> bool {
    true
}
fn default_jitter_ms() -> u32 {
    30
}
fn default_stream_width() -> u32 {
    0
}
fn default_keyframe_secs() -> u32 {
    crate::consts::DEFAULT_KEYFRAME_SECS
}
fn default_minimize_on_close() -> bool {
    true
}
fn default_minimize_to_tray() -> bool {
    true
}
fn default_log_panel_height() -> u32 {
    240
}
fn default_log_area_visible() -> bool {
    false
}
/// 自动更新检查周期默认 360 分钟（6 小时）：既不会对版本服务器造成无谓压力，
/// 也保证一个工作日内至少有一次自动检查机会。
fn default_update_interval_min() -> u32 {
    360
}
/// 其余钳到 1..=`UPDATE_INTERVAL_MAX_MIN`——1 分钟是用户规格的间隔下限，
/// 1 年（525600 分钟）是上限兜底，防手写/旧配置中的越界值打爆轮询。
pub fn clamp_update_interval_min(v: u32) -> u32 {
    const MAX_MINUTES: u32 = 525_600; // 1 年
    if v == 0 {
        0
    } else {
        v.clamp(1, MAX_MINUTES)
    }
}
fn default_update_channel() -> String {
    "stable".into()
}
/// 用户显式档位（15/30/60/300/0=关闭）经设置页写入。
fn default_pin_refresh_secs() -> u64 {
    crate::config::PIN_REFRESH_DEFAULT_SECS
}

/// UI 规范 v2 §3.2（Moonlight F6 干净视频原则）：流化统计行默认隐藏，
/// 设置页「显示统计」开关为性能覆盖项——默认关。
fn default_show_stats() -> bool {
    false
}

/// 屏幕常亮默认**开启**（R5）：远控会话中被控端熄屏/锁屏直接导致黑屏事故，
/// 默认保画面可用；介意功耗的用户可在设置页关闭。
fn default_keep_display_awake() -> bool {
    true
}
/// 界面语言默认 zh-CN（R2 P1）：产品主要面向中文用户，英文为显式选择项；
/// 旧配置 JSON 缺字段经 serde default 自动获得，无需迁移。
fn default_language() -> String {
    "zh-CN".into()
}

/// 唯一入口。接受 `IP` / `IP:端口` / `域名` / `域名:端口`；端口缺省 =
/// 协议默认端口（[`crate::consts::DEFAULT_PORT`]），范围 1–65535。
/// 名称缺省 = 地址本身（用户改名走设置页列表，不做强制填写）。
/// 非法输入返回可读错误文案（设置页红字直出），不做静默纠正。
pub fn parse_static_host(input: &str) -> Result<StaticHost> {
    use crate::HermitixError;
    let input = input.trim();
    if input.is_empty() {
        return Err(HermitixError::Config("地址不能为空".into()));
    }
    // 拆 host:port。仅按最后一个冒号拆（容忍 IPv6 字面量写法中端口前的冒号；
    // 无端口 IPv6 裸地址不含冒号歧义时整体作为主机名处理）。
    let (addr_part, port) = match input.rsplit_once(':') {
        Some((a, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => {
            let port: u16 = p
                .parse()
                .map_err(|_| HermitixError::Config(format!("端口「{p}」超出 1–65535 范围")))?;
            if port == 0 {
                return Err(HermitixError::Config("端口不能为 0".into()));
            }
            (a, port)
        }
        // 无端口段（或冒号后含非数字 → 整体视为主机名，交给字符校验裁决）
        _ => (input, crate::consts::DEFAULT_PORT),
    };
    let addr = addr_part.trim();
    if addr.is_empty() {
        return Err(HermitixError::Config("地址不能为空".into()));
    }
    // 地址字符校验：字母/数字/点/冒号/连字符 + IPv6 方括号（覆盖
    // IPv4/IPv6/域名）。方括号保留在 addr 内——拼回 "{addr}:{port}" 即
    // Rust ToSocketAddrs 可解析的 IPv6 套接字地址。空格、斜杠、路径、
    // 用户信息等一律拒绝——这里不是 URL 解析器。
    if !addr
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b':' | b'-' | b'[' | b']'))
    {
        return Err(HermitixError::Config(format!(
            "地址「{addr}」含非法字符——只支持 IP 或域名（可带 :端口）"
        )));
    }
    Ok(StaticHost {
        name: addr.to_string(),
        addr: addr.to_string(),
        port,
    })
}

impl Default for Config {
    fn default() -> Self {
        Self {
            window_width: 0,
            window_height: 0,
            device_name: format!("hermitix-{}", std::process::id()),
            port: crate::consts::DEFAULT_PORT,
            role: RoleMode::Dual,
            fps: crate::consts::DEFAULT_FPS,
            jpeg_quality: crate::consts::DEFAULT_JPEG_QUALITY,
            audio_enabled: default_audio_enabled(),
            audio_volume: default_audio_volume(),
            auto_discover: default_auto_discover(),
            device_list_tile: default_device_list_tile(),
            single_instance: default_single_instance(),
            approval_mode: default_approval_mode(),
            approval_mode_ui: false,
            jitter_ms: default_jitter_ms(),
            capture_backend: CaptureBackend::Cpu,
            gpu_adapter: 0,
            capture_monitor: 0,
            capture_window: String::new(),
            stream_width: default_stream_width(),
            stream_height: 0,
            bitrate_kbps: 0,
            keyframe_secs: default_keyframe_secs(),
            minimize_on_close: default_minimize_on_close(),
            minimize_to_tray: default_minimize_to_tray(),
            log_panel_height: default_log_panel_height(),
            log_area_visible: default_log_area_visible(),
            keybindings: Vec::new(),
            keymap: BTreeMap::new(),
            update_interval_min: default_update_interval_min(),
            auto_download: false,
            auto_apply: false,
            update_channel: default_update_channel(),
            last_update_check: 0,
            immersive_on_connect: None,
            theme: ThemeChoice::Light,
            show_stats: default_show_stats(),
            keep_display_awake: default_keep_display_awake(),
            video_encoder: VideoEncoderChoice::Auto,
            video_decoder: VideoDecoderChoice::Auto,
            screen_mode: ScreenMode::PrimaryOnly,
            language: default_language(),
            static_hosts: Vec::new(),
            allow_reboot_host: false,
            auto_boot_start: false,
            pin_refresh_secs: default_pin_refresh_secs(),
            host_display: HostDisplay::default(),
            client_display: ClientDisplay::default(),
            port_mode: PortMode::Auto,
            cipher_choice: CipherChoice::Auto,
            game_mode: false,
            game_exit_combo: String::new(),
            vdd_backend: "auto".to_string(),
        }
    }
}

///
/// 设计文档 §4.3 要求它作为**类型化**字段 `ClientDisplay.window_mode` 存在。
/// 直接删旧字段会让老用户的设置**静默丢失**——那是静默失败，不做。
///
/// ## 语义
///
/// - 旧字段有值 → 映射成 window_mode（未知字符串回落 `Window`，不报错也不猜）；
/// - 迁移后把旧字段清空（`skip_serializing` 保证下次保存不再写回，重复加载幂等）；
/// - 旧字段无值 → 什么都不做（新配置本来就没有它）。
pub fn migrate_immersive_on_connect(cfg: &mut Config) {
    let Some(legacy) = cfg.immersive_on_connect.take() else {
        return;
    };
    cfg.client_display.window_mode = match legacy.trim() {
        "fullscreen" => crate::WindowMode::Fullscreen,
        "borderless" => crate::WindowMode::Borderless,
        // "windowed" 与一切未知值都回落常规窗口（与旧 ImmersiveMode::from_config 一致）。
        _ => crate::WindowMode::Window,
    };
}
impl Config {
    /// 严禁 %TEMP% / 用户主目录；旧 `~/.config/hermitix-twin/` 由启动迁移接管）。
    pub fn path() -> PathBuf {
        crate::paths::config_path()
    }

    /// 读取配置；文件不存在或损坏时安全回退默认值。
    /// （迁移兜底：启动时 `paths::migrate_legacy_files` 已尽力复制，这里兜底读）。
    pub fn load() -> Self {
        let path = Self::path();
        let text = std::fs::read_to_string(&path)
            .or_else(|_| std::fs::read_to_string(crate::paths::legacy_config_path()));
        match text {
            Ok(text) => {
                let mut cfg: Config = serde_json::from_str(&text).unwrap_or_default();
                let has_explicit_screen_mode = serde_json::from_str::<serde_json::Value>(&text)
                    .ok()
                    .and_then(|v| v.get("screen_mode").map(|_| ()))
                    .is_some();
                migrate_screen_mode(&mut cfg, !has_explicit_screen_mode);
                let _skipped = migrate_legacy_keybindings(&mut cfg);
                // 0=关闭轮换合法保留，越界回落默认 60。
                cfg.pin_refresh_secs = clamp_pin_refresh_secs(cfg.pin_refresh_secs);
                migrate_immersive_on_connect(&mut cfg);
                cfg
            }
            Err(_) => Self::default(),
        }
    }

    /// 保存前同步双端耦合显示参数（R3）。
    ///
    /// ## 为什么在保存前做
    ///
    /// 本软件默认同时可作服务端与客户端（`RoleMode::Dual`），双端显示配置
    /// 分存两个独立键。但分辨率/帧率/HDR 这类参数在语义上是**一份约定**：
    /// 客户端要 60fps 而服务端按 30 编码，要么浪费带宽要么卡顿。因此用户
    /// 在任一侧改这些参数后，保存时必须让另一侧跟随。
    ///
    /// 非耦合参数（客户端多屏选择、服务端关屏）**不同步**——同步反而是错的。
    ///
    /// # 参数
    /// - `source`：用户刚在哪一侧改的。由 UI 依用户最后操作的面板传入；
    ///   无法判定时应传 [`SyncSource::Host`]（主机是编码方，语义上更像源头）。
    ///
    /// # 返回
    /// 实际同步了哪些参数，UI 可展示为「已同步：帧率」。两侧已一致时为空。
    pub fn sync_display_profiles(&mut self, source: SyncSource) -> SyncReport {
        sync_coupled_params(&mut self.host_display, &mut self.client_display, source)
    }
    /// 保存配置。
    pub fn save(&self) -> Result<()> {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| crate::HermitixError::Config(e.to_string()))?;
        }
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| crate::HermitixError::Config(e.to_string()))?;
        // 目标文件再写** → 进程崩溃 / 断电 / 磁盘满发生在半途 ⇒ config.json 只剩半截
        // JSON → 用户**全部设置丢失**。这与 hermitix_session::trust::TrustStore::save()
        // 配置也对齐同一范式（「一处有一处没有」）。
        //
        // 口径：临时文件与目标**同目录**（跨设备 rename 会失败，同目录才保证原子）；
        // rename 失败则清掉临时文件，不留半成品。
        let mut tmp = path.clone().into_os_string();
        tmp.push(".tmp");
        let tmp = std::path::PathBuf::from(tmp);
        std::fs::write(&tmp, &text).map_err(|e| crate::HermitixError::Config(e.to_string()))?;
        if let Err(e) = std::fs::rename(&tmp, &path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(crate::HermitixError::Config(format!(
                "配置原子替换失败：{e}"
            )));
        }
        Ok(())
    }

    /// 添加静态主机（F-DIS-003）：按 addr:port 去重（重复添加刷新名称），
    /// 超出 [`STATIC_HOSTS_MAX`] 拒绝并报错（用户显式录入的数据不静默丢弃）。
    pub fn add_static_host(&mut self, host: StaticHost) -> Result<()> {
        if self.static_hosts.len() >= STATIC_HOSTS_MAX {
            return Err(crate::HermitixError::Config(format!(
                "静态主机数量已达上限 {STATIC_HOSTS_MAX} 台，请先删除不再使用的条目"
            )));
        }
        match self
            .static_hosts
            .iter_mut()
            .find(|h| h.addr == host.addr && h.port == host.port)
        {
            Some(existing) => {
                existing.name = host.name;
                Ok(())
            }
            None => {
                self.static_hosts.push(host);
                Ok(())
            }
        }
    }

    /// 删除静态主机（按 addr:port 定位）；未命中静默返回（幂等删除）。
    pub fn remove_static_host(&mut self, addr: &str, port: u16) {
        self.static_hosts
            .retain(|h| !(h.addr == addr && h.port == port));
    }

    /// 查找静态主机（addr:port 定位；下拉选中回查用）。
    pub fn static_host_for(&self, addr: &str, port: u16) -> Option<&StaticHost> {
        self.static_hosts
            .iter()
            .find(|h| h.addr == addr && h.port == port)
    }
}

// 测试按规则 22（单代码文件 ≤800 行）拆到同目录子模块；`use super::*` 保持可见性不变。
#[cfg(test)]
mod config_tests;
#[cfg(test)]
mod config_tests_split;
// approval_mode 默认翻开（阶段2a ③）专用断言：config_tests.rs 并行任务在用，
// 不碰；新断言落独立文件。
#[cfg(test)]
mod config_approval_mode;
