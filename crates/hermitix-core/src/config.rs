//! 本地配置：设备名、端口、角色、画质偏好。

use crate::keybinding::{migrate_legacy_keymap, KeyBinding};
use crate::{Result, RoleMode};
use crate::model::TrustedAuth;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// 授权记录数量上限（M4-D）：防配置无限膨胀，超出丢弃最旧一条。
pub const AUTH_TRUSTED_MAX: usize = 16;

/// 静态主机（F-DIS-003）数量上限：防配置无限膨胀；跨网段手工维护场景
/// 十几台已远超实际需要。超出后新添加被拒绝并报错（不静默丢弃旧条目——
/// 与授权记录「丢最旧」不同，静态主机是用户显式录入的数据）。
pub const STATIC_HOSTS_MAX: usize = 16;

/// 配对码自动轮换周期默认值（秒）。防「码被旁人看到/录屏」的默认强度：
/// 短到不影响正常连接流程，长到不把「等对端输码」变成竞速。可配置化后
/// （v0.8.0）本常量仅作缺省与非法值回落锚。
pub const PIN_REFRESH_DEFAULT_SECS: u64 = 60;

/// 配对码轮换周期钳制（纯函数，单测覆盖）：0 = 用户显式关闭自动轮换
/// （仅手动刷新，合法档位）；10..=3600 秒透传（下限防“每码一换”把
/// 对端输入变成竞速，上限防“形同不轮换”）；其余值（含 1..9 与越界值）
/// 回落默认 60——手改配置文件写入的野值不得把轮变换成没锁的门。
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

/// 界面主题（v0.4.8 颜色重构）：设置页主题选择器的持久化值。
/// 色板数据与运行时物化见 `hermitix-twin/src/theme.rs`（WCAG AA 校准）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    /// 跟随系统亮暗：亮 → 所选主题亮板，暗 → 所选主题暗板；
    /// 未选主题时默认 brand（紫罗兰）系。
    #[default]
    Auto,
    /// SaaS 靛蓝系（#3d5afe）。
    Saas,
    /// 移动绿系（#00b578）。
    Mobile,
    /// 商务红系（#ff4d4f）。
    Commerce,
    /// 品牌紫罗兰系（#7c6cf5）。
    Brand,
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
    /// 单实例模式：重复启动时聚焦已开窗口并退出新进程（设置页可关，便于测试多开）。
    #[serde(default = "default_single_instance")]
    pub single_instance: bool,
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
    /// 输出宽度；v0.4.0.1 起默认 0 = 原生分辨率（清晰度优先，不再把
    /// 1080p/2K/4K 显示器统一降采样到 1280 宽）；1280 为旧版等比缩窄行为，
    /// 低带宽场景仍可在设置页显式选择。
    #[serde(default = "default_stream_width")]
    pub stream_width: u32,
    /// 输出高度；0 表示按宽度等比缩放，非 0 时输出精确宽×高。
    #[serde(default)]
    pub stream_height: u32,
    /// H.264 码率（kbps）；0 表示按分辨率与画质自动估算。
    #[serde(default)]
    pub bitrate_kbps: u32,
    /// GOP 关键帧间隔（秒）：0 = 每帧 IDR（v0.4.1 及以前的默认行为，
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
    /// 与 v0.3.0 及以前「折叠成一条状态栏」的形态不同：关闭态不留任何底部残条。
    #[serde(default = "default_log_area_visible")]
    pub log_area_visible: bool,
    /// 客户端按键映射（按键映射 P3，方案 §4.4 结构化模型）：
    /// 组合 → 组合绑定表（含裸修饰特例）。旧 `keymap`（BTreeMap 单键改名）
    /// 读取时自动升级进本表（`migrate_legacy_keymap`，坏行跳过并计数）。
    /// 存储只存结构化（Q4）；「高级文本」仅导入导出视图。
    #[serde(default)]
    pub keybindings: Vec<KeyBinding>,
    /// 【已废弃·仅迁移】旧版单键改名映射。新保存链路不再写入；读取时经
    /// `migrate_legacy_keymap` 升级进 `keybindings` 后清空。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub keymap: BTreeMap<String, String>,
    /// 自动更新检查周期（**分钟**，v0.5.0 起替代原小时粒度字段）；0 = 仅手动检查。
    /// 合法范围 0 或 1..=525600（1 分钟 ~ 1 年），其余值由 `clamp_update_interval_min`
    /// 钳制——最短间隔 1 分钟（用户规格下限）。
    #[serde(default = "default_update_interval_min")]
    pub update_interval_min: u32,
    /// 发现新版本后自动下载（仍需用户确认重启应用；`auto_apply` 打开时全自动）。
    #[serde(default)]
    pub auto_download: bool,
    /// 发现新版本后**自动下载并安装、随后自动重启**（v0.5.0）：下载校验通过即等效于
    /// 用户点击「应用并重启」，无需人工介入；失败仍走重试/回滚链路并写更新日志。
    #[serde(default)]
    pub auto_apply: bool,
    /// 更新通道：stable / beta（beta 制品线尚未开放，仅预留）。
    #[serde(default = "default_update_channel")]
    pub update_channel: String,
    /// 上次成功检查更新的 Unix  epoch 秒（0 = 从未检查；启动据此判定周期是否到期）。
    #[serde(default)]
    pub last_update_check: u64,
    /// 观看连接成功后的沉浸模式（v0.3.5）："windowed"（默认，常规窗口）/
    /// "fullscreen"（全屏）/ "borderless"（无边框窗口）。仅作「自动进入」默认值，
    /// 会话中仍可随时用 F11/ESC/☰ 菜单切换；切换不写回本字段。
    #[serde(default = "default_immersive_on_connect")]
    pub immersive_on_connect: String,
    /// 已授权登录的目标设备列表（M4-D）：凭证校验通过后写入。
    /// **仅设备名 + 主机账号 + 授权时间，绝不包含口令**；上限
    /// `AUTH_TRUSTED_MAX` 条（超出丢弃最旧）。旧配置缺省 = 空列表。
    #[serde(default)]
    pub trusted_auth: Vec<TrustedAuth>,
    /// 界面主题（v0.4.8）：Auto = 跟随系统亮暗（默认品牌紫罗兰色相）；
    /// 显式选定某主题时，亮暗仍跟随系统、仅切换色相。
    #[serde(default)]
    pub theme: ThemeChoice,
    /// 是否显示帧率/码率等统计行（v0.5.4 用户需求「帧率等数据的显示（可隐藏）」）：
    /// 主机页「↑ fps·Mbps·片/s」与观看页「↓ fps·Mbps·丢帧·音频水位」两处
    /// 统计 Label 的显隐总开关。默认显示；关闭后两处统计隐藏，数据仍照常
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
    /// 配对码自动轮换周期（秒，v0.8.0 起可配置）：开启共享期间每此周期
    /// 自动更换配对码（旧码对新连接立即失效；在途会话不受影响）。
    /// 0 = 不自动轮换（仅「刷新配对码」手动换）；合法范围 10..=3600，
    /// 野值由 `clamp_pin_refresh_secs` 回落默认 60。旧配置缺字段 = 60
    /// （v0.8.0 之前的固定行为）。
    #[serde(default = "default_pin_refresh_secs")]
    pub pin_refresh_secs: u64,
}

/// R6 P1 旧配置迁移（纯函数，单测覆盖）：v0.5.x 及以前的旧 JSON 没有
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

fn default_audio_enabled() -> bool {
    true
}
fn default_audio_volume() -> f32 {
    0.8
}
fn default_auto_discover() -> bool {
    true
}
fn default_single_instance() -> bool {
    true
}
fn default_jitter_ms() -> u32 {
    30
}
/// v0.4.0.1：默认输出宽度 1280 → 0（原生分辨率）。任何显示器都不再被
/// 强制缩到 1280 宽——这是「画面糊」的最大单一根因。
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
/// 日志区域默认**完全隐藏**（v0.3.1 起）：☰ 菜单「显示日志区域」按需打开。
/// 旧版（≤v0.3.0）折叠态会在底部留一条状态栏残条，用户反馈不可接受。
fn default_log_area_visible() -> bool {
    false
}
/// 自动更新检查周期默认 360 分钟（6 小时）：既不会对版本服务器造成无谓压力，
/// 也保证一个工作日内至少有一次自动检查机会。
fn default_update_interval_min() -> u32 {
    360
}
/// 检查周期钳制（纯函数，单测覆盖）：0 = 仅手动检查（原样保留该语义值）；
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
/// 配对码轮换周期默认 60 秒（v0.8.0 前即此固定值）：配置缺字段时保持一致，
/// 用户显式档位（15/30/60/300/0=关闭）经设置页写入。
fn default_pin_refresh_secs() -> u64 {
    crate::config::PIN_REFRESH_DEFAULT_SECS
}

/// 统计行默认**显示**（v0.5.4）：用户可就 fps/码率/丢帧/音频水位一键隐藏
/// （设置页常规分区开关），但默认给——远控排查卡顿/糊画面时这两个数字是
/// 第一现场证据，缺省隐藏会加大报障沟通成本。
fn default_show_stats() -> bool {
    true
}

/// 屏幕常亮默认**开启**（R5）：远控会话中被控端熄屏/锁屏直接导致黑屏事故，
/// 默认保画面可用；介意功耗的用户可在设置页关闭。
fn default_keep_display_awake() -> bool {
    true
}
fn default_immersive_on_connect() -> String {
    "windowed".into()
}

/// 界面语言默认 zh-CN（R2 P1）：产品主要面向中文用户，英文为显式选择项；
/// 旧配置 JSON 缺字段经 serde default 自动获得，无需迁移。
fn default_language() -> String {
    "zh-CN".into()
}

/// 静态主机输入解析（F-DIS-003 纯函数，单测覆盖）：设置页「地址」输入框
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
            let port: u16 = p.parse().map_err(|_| {
                HermitixError::Config(format!("端口「{p}」超出 1–65535 范围"))
            })?;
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
            device_name: format!("hermitix-{}", std::process::id()),
            port: crate::consts::DEFAULT_PORT,
            role: RoleMode::Dual,
            fps: crate::consts::DEFAULT_FPS,
            jpeg_quality: crate::consts::DEFAULT_JPEG_QUALITY,
            audio_enabled: default_audio_enabled(),
            audio_volume: default_audio_volume(),
            auto_discover: default_auto_discover(),
            single_instance: default_single_instance(),
            jitter_ms: default_jitter_ms(),
            capture_backend: CaptureBackend::Cpu,
            gpu_adapter: 0,
            capture_monitor: 0,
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
            immersive_on_connect: default_immersive_on_connect(),
            trusted_auth: Vec::new(),
            theme: ThemeChoice::Auto,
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
        }
    }
}

impl Config {
    /// 配置文件路径：应用自身目录 `config.json`（v0.3.2 起统一由 paths 总闸解析，
    /// 严禁 %TEMP% / 用户主目录；旧 `~/.config/hermitix-twin/` 由启动迁移接管）。
    pub fn path() -> PathBuf {
        crate::paths::config_path()
    }

    /// 读取配置；文件不存在或损坏时安全回退默认值。
    /// 新路径缺失时回读旧版 `~/.config/hermitix-twin/config.json`
    /// （迁移兜底：启动时 `paths::migrate_legacy_files` 已尽力复制，这里兜底读）。
    pub fn load() -> Self {
        let path = Self::path();
        let text = std::fs::read_to_string(&path).or_else(|_| {
            std::fs::read_to_string(crate::paths::legacy_config_path())
        });
        match text {
            Ok(text) => {
                let mut cfg: Config =
                    serde_json::from_str(&text).unwrap_or_default();
                let has_explicit_screen_mode = serde_json::from_str::<serde_json::Value>(&text)
                    .ok()
                    .and_then(|v| v.get("screen_mode").map(|_| ()))
                    .is_some();
                migrate_screen_mode(&mut cfg, !has_explicit_screen_mode);
                let _skipped = migrate_legacy_keybindings(&mut cfg);
                // 配对码轮换周期野值归一（手改配置/旧版本写入的越界值）：
                // 0=关闭轮换合法保留，越界回落默认 60。
                cfg.pin_refresh_secs = clamp_pin_refresh_secs(cfg.pin_refresh_secs);
                cfg
            }
            Err(_) => Self::default(),
        }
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
        std::fs::write(&path, text).map_err(|e| crate::HermitixError::Config(e.to_string()))
    }

    /// 记录一次成功授权（M4-D）：同设备同账号刷新时间戳；**不接收口令参数**，
    /// 从签名上杜绝口令落盘。列表超 `AUTH_TRUSTED_MAX` 条时丢弃最旧一条。
    pub fn record_trusted_auth(&mut self, device: &str, user: &str, at: u64) {
        self.trusted_auth
            .retain(|t| !(t.device == device && t.user == user));
        self.trusted_auth.push(TrustedAuth {
            device: device.to_string(),
            user: user.to_string(),
            at,
        });
        while self.trusted_auth.len() > AUTH_TRUSTED_MAX {
            self.trusted_auth.remove(0);
        }
    }

    /// 查询某设备已授权的主机账号（最新一条；无记录返回 None）。
    pub fn trusted_user_for(&self, device: &str) -> Option<&str> {
        self.trusted_auth
            .iter()
            .rev()
            .find(|t| t.device == device)
            .map(|t| t.user.as_str())
    }

    /// 清除全部授权记录（设置页「清除全部授权记录」；不含口令，仅作状态重置）。
    pub fn clear_trusted_auth(&mut self) {
        self.trusted_auth.clear();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_config_gets_safe_video_and_keymap_defaults() {
        let cfg: Config = serde_json::from_str(
            r#"{"device_name":"legacy","port":48010,"role":"Dual","fps":20,"jpeg_quality":72}"#,
        )
        .unwrap();
        assert_eq!(cfg.capture_backend, CaptureBackend::Cpu);
        assert_eq!(cfg.capture_monitor, 0);
        // v0.4.0.1：缺省流宽从 1280 改为 0（原生分辨率）——旧配置（JSON 里
        // 没有 stream_width 字段）升级后自动获得原生清晰度，无需手动改设置。
        assert_eq!(cfg.stream_width, 0);
        assert_eq!(cfg.stream_height, 0);
        assert_eq!(cfg.bitrate_kbps, 0);
        assert!(cfg.minimize_on_close);
        // 托盘最小化同样向后兼容：旧配置缺省即启用（关闭按钮最小化到通知区域）。
        assert!(cfg.minimize_to_tray);
        assert!(cfg.keymap.is_empty());
        // 日志面板高度同样向后兼容：旧配置缺省即取默认 240px（v0.2.9 起可拖拽持久化）。
        assert_eq!(cfg.log_panel_height, 240);
        // 日志区域可见性向后兼容：旧配置缺省 = 完全隐藏（v0.3.1 起 ☰ 菜单控制，
        // 不再默认折叠成底部残条）。
        assert!(!cfg.log_area_visible);
        // 自动更新字段同样向后兼容：旧配置文件缺省即取默认（每 360 分钟/手动下载/
        // 不自动应用/stable）；旧版 JSON 中的 update_interval_hours 为未知字段被忽略，
        // 属「不兼容旧代码」纪律下的有意丢弃（小时粒度字段已在 v0.5.0 移除）。
        assert_eq!(cfg.update_interval_min, 360);
        assert!(!cfg.auto_download);
        assert!(!cfg.auto_apply);
        assert_eq!(cfg.update_channel, "stable");
        assert_eq!(cfg.last_update_check, 0);
        // roundtrip 保持 last_update_check（设置页“上次检查”的数据源）。
        let mut cfg2 = cfg.clone();
        cfg2.last_update_check = 1_700_000_000;
        let json = serde_json::to_string(&cfg2).unwrap();
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back.last_update_check, 1_700_000_000);
    }

    #[test]
    fn keybindings_structured_roundtrip_and_legacy_keymap_upgrade() {
        // 新结构：组合 → 组合 roundtrip（P3 KeyBinding）
        let mut cfg = Config::default();
        cfg.keybindings.push(crate::keybinding::KeyBinding {
            from: crate::keybinding::KeyCombo::parse_text("f1").unwrap(),
            to: crate::keybinding::KeyCombo::parse_text("home").unwrap(),
        });
        cfg.keybindings.push(crate::keybinding::KeyBinding {
            from: crate::keybinding::KeyCombo::parse_text("ctrl+alt+f1").unwrap(),
            to: crate::keybinding::KeyCombo::parse_text("ctrl+alt+delete").unwrap(),
        });
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.keybindings.len(), 2);
        assert_eq!(decoded.keybindings[1].to.key.as_deref(), Some("delete"));

        // 旧格式 config.json：keymap 单键表读取时自动升级进 keybindings（D5）。
        // serde 反序列化不含迁移逻辑（迁移在 load() 内执行）；此处对反序列化
        // 产物调用与 load() 相同的迁移函数（不写盘，符合单测落盘纪律）。
        let legacy = r#"{
            "device_name":"x","port":48010,"role":"Dual","fps":30,"jpeg_quality":80,
            "keymap": {"f12":"delete","f1":"home","bad":"enter"}
        }"#;
        let mut up: Config = serde_json::from_str(legacy).unwrap();
        let skipped = migrate_legacy_keybindings(&mut up);
        assert_eq!(skipped, 1, "坏行 bad=enter 应跳过 1 条");
        assert_eq!(up.keybindings.len(), 2);
        assert!(
            up.keymap.is_empty(),
            "迁移后旧字段清空（下次 save 不回写）"
        );
        let f12 = up
            .keybindings
            .iter()
            .find(|b| b.from.key.as_deref() == Some("f12"))
            .expect("f12=delete 应升级成功");
        assert_eq!(f12.to.key.as_deref(), Some("delete"));
        // 升级结果 roundtrip：结构化表稳定持久化
        let json = serde_json::to_string(&up).unwrap();
        let again: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(again.keybindings, up.keybindings);
        assert!(again.keymap.is_empty());
    }

    #[test]
    fn log_panel_height_roundtrip_preserves_dragged_size() {
        let cfg = Config { log_panel_height: 320, ..Default::default() };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.log_panel_height, 320);
    }

    #[test]
    fn show_stats_roundtrip_and_default_visible() {
        // v0.5.4：统计行默认显示（远控排查的第一现场证据）；关闭可持久化。
        assert!(Config::default().show_stats);
        let cfg = Config { show_stats: false, ..Default::default() };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert!(!decoded.show_stats);
        // 旧配置 JSON 缺字段 → serde default 补默认显示。
        let legacy = r#"{"device_name":"x","port":48010,"role":"Dual","fps":30,"jpeg_quality":80}"#;
        let decoded: Config = serde_json::from_str(legacy).unwrap();
        assert!(decoded.show_stats);
    }

    #[test]
    fn keep_display_awake_roundtrip_and_default_on() {
        // R5：默认开启（远控会话中锁屏 = DXGI 黑屏事故）；关闭可持久化；
        // 旧配置 JSON 缺字段 → serde default 补默认开启。
        assert!(Config::default().keep_display_awake);
        let cfg = Config { keep_display_awake: false, ..Default::default() };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert!(!decoded.keep_display_awake);
        let legacy = r#"{"device_name":"x","port":48010,"role":"Dual","fps":30,"jpeg_quality":80}"#;
        let decoded: Config = serde_json::from_str(legacy).unwrap();
        assert!(decoded.keep_display_awake);
    }

    #[test]
    fn video_encoder_decoder_roundtrip_and_legacy_default_auto() {
        // R4：默认 Auto（= v0.5.x 及以前的探测-回退行为）；显式档位可持久化；
        // 旧配置 JSON 缺字段 → serde default 补 Auto。
        assert_eq!(Config::default().video_encoder, VideoEncoderChoice::Auto);
        assert_eq!(Config::default().video_decoder, VideoDecoderChoice::Auto);
        let cfg = Config {
            video_encoder: VideoEncoderChoice::JpegSw,
            video_decoder: VideoDecoderChoice::H264Hw,
            ..Default::default()
        };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.video_encoder, VideoEncoderChoice::JpegSw);
        assert_eq!(decoded.video_decoder, VideoDecoderChoice::H264Hw);
        let legacy = r#"{"device_name":"x","port":48010,"role":"Dual","fps":30,"jpeg_quality":80}"#;
        let decoded: Config = serde_json::from_str(legacy).unwrap();
        assert_eq!(decoded.video_encoder, VideoEncoderChoice::Auto);
        assert_eq!(decoded.video_decoder, VideoDecoderChoice::Auto);
    }

    #[test]
    fn screen_mode_roundtrip_and_legacy_migration() {
        // R6 P1：默认仅电脑屏幕；显式档位可持久化；旧 JSON 缺字段 → serde 补默认。
        assert_eq!(Config::default().screen_mode, ScreenMode::PrimaryOnly);
        let cfg = Config {
            screen_mode: ScreenMode::SecondaryOnly,
            capture_monitor: 2,
            ..Default::default()
        };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.screen_mode, ScreenMode::SecondaryOnly);
        assert_eq!(decoded.capture_monitor, 2);
        // R6 P2（v0.11）：复制模式可持久化（snake_case = "mirror"）。
        let cfg = Config {
            screen_mode: ScreenMode::Mirror,
            ..Default::default()
        };
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(
            json.contains("\"screen_mode\":\"mirror\""),
            "复制模式序列化值: {json}"
        );
        let decoded: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.screen_mode, ScreenMode::Mirror);

        // 迁移纯函数：旧配置（无字段）+ 推副屏 → 仅第二屏（保行为）；
        // 旧配置 + 主屏 → 保持默认；显式字段 → 尊重显式值。
        let mut cfg = Config { capture_monitor: 3, ..Default::default() };
        migrate_screen_mode(&mut cfg, true);
        assert_eq!(cfg.screen_mode, ScreenMode::SecondaryOnly);
        let mut cfg = Config::default();
        migrate_screen_mode(&mut cfg, true);
        assert_eq!(cfg.screen_mode, ScreenMode::PrimaryOnly);
        let mut cfg = Config { capture_monitor: 3, screen_mode: ScreenMode::PrimaryOnly, ..Default::default() };
        migrate_screen_mode(&mut cfg, false);
        assert_eq!(cfg.screen_mode, ScreenMode::PrimaryOnly);
    }

    #[test]
    fn log_area_visibility_roundtrip_and_default_hidden() {
        // 默认完全隐藏：☰ 菜单打开前窗口底部没有任何日志残条。
        assert!(!Config::default().log_area_visible);
        let cfg = Config { log_area_visible: true, ..Default::default() };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert!(decoded.log_area_visible);
    }

    /// 配对码轮换周期钳制（v0.8.0 可配置化的纯函数锁）：0=关闭轮换
    /// 合法保留；10..=3600 透传；小于 10（「每码一换」竞速）与越界值
    /// 回落默认 60——手改配置的野值不得把轮换变成没锁的门。
    #[test]
    fn clamp_pin_refresh_secs_locks_presets_and_rebounds_wilds() {
        assert_eq!(clamp_pin_refresh_secs(0), 0, "关闭轮换是合法档位");
        assert_eq!(clamp_pin_refresh_secs(60), 60);
        assert_eq!(clamp_pin_refresh_secs(15), 15);
        assert_eq!(clamp_pin_refresh_secs(300), 300);
        assert_eq!(clamp_pin_refresh_secs(10), 10, "10s 下限含");
        assert_eq!(clamp_pin_refresh_secs(3600), 3600, "3600s 上限含");
        assert_eq!(
            clamp_pin_refresh_secs(1),
            PIN_REFRESH_DEFAULT_SECS,
            "1s 竞速档回落"
        );
        assert_eq!(clamp_pin_refresh_secs(9), PIN_REFRESH_DEFAULT_SECS);
        assert_eq!(
            clamp_pin_refresh_secs(3601),
            PIN_REFRESH_DEFAULT_SECS,
            "越界回落"
        );
        assert_eq!(clamp_pin_refresh_secs(999_999), PIN_REFRESH_DEFAULT_SECS);
    }

    /// 配对码轮换周期序列化往返与旧配置兼容（v0.8.0 前固定 60s）：
    /// 旧 JSON 缺字段经 serde default 得 60，行为与 v0.8.0 前一致。
    #[test]
    fn pin_refresh_secs_roundtrip_and_legacy_defaults_60() {
        assert_eq!(Config::default().pin_refresh_secs, PIN_REFRESH_DEFAULT_SECS);
        let cfg = Config {
            pin_refresh_secs: 0,
            ..Default::default()
        };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.pin_refresh_secs, 0, "关闭轮换可序列化保持");
        let legacy = r#"{"device_name":"x","port":48010,"role":"Dual","fps":30,"jpeg_quality":80}"#;
        let decoded: Config = serde_json::from_str(legacy).unwrap();
        assert_eq!(decoded.pin_refresh_secs, 60, "旧配置缺字段 = 历史固定行为");
        // load() 对野值归一（不走磁盘，直接复用 load 的归一表达式语义）。
        let wild: Config = serde_json::from_str(
            r#"{"device_name":"x","port":48010,"role":"Dual","fps":30,"jpeg_quality":80,"pin_refresh_secs":3}"#,
        )
        .unwrap();
        assert_eq!(clamp_pin_refresh_secs(wild.pin_refresh_secs), 60);
    }

    #[test]
    fn keyframe_secs_roundtrip_and_default_one_second() {
        // v0.4.2：GOP 默认约 1 秒；旧配置 JSON 缺字段经 serde default 自动获得。
        assert_eq!(Config::default().keyframe_secs, 1);
        let cfg = Config { keyframe_secs: 0, ..Default::default() };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.keyframe_secs, 0, "0 = 每帧 IDR（旧行为）可显式保留");
        // 无 keyframe_secs 字段的旧 JSON → 反序列化得到默认 1。
        let legacy = r#"{"device_name":"x","port":48010,"role":"Dual","fps":30,"jpeg_quality":80}"#;
        let decoded: Config = serde_json::from_str(legacy).unwrap();
        assert_eq!(decoded.keyframe_secs, 1);
    }

    #[test]
    fn trusted_auth_roundtrip_never_carries_password() {
        // M4-D：授权记录只含设备+账号+时间；序列化产物里禁止出现口令字样。
        let mut cfg = Config::default();
        cfg.record_trusted_auth("DESKTOP-KR72GQ6", r".\alice", 1_700_000_000);
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(
            decoded.trusted_user_for("DESKTOP-KR72GQ6"),
            Some(r".\alice")
        );
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(!json.contains("password"), "授权记录禁止携带口令: {json}");
        assert!(!json.contains("口令"), "授权记录禁止携带口令: {json}");
        // 未知设备无记录。
        assert_eq!(cfg.trusted_user_for("other-host"), None);
    }

    #[test]
    fn trusted_auth_refresh_and_cap() {
        let mut cfg = Config::default();
        // 同设备同账号重复授权只留一条并刷新时间。
        cfg.record_trusted_auth("h1", "u1", 100);
        cfg.record_trusted_auth("h1", "u1", 200);
        assert_eq!(cfg.trusted_auth.len(), 1);
        assert_eq!(cfg.trusted_auth[0].at, 200);
        assert_eq!(cfg.trusted_user_for("h1"), Some("u1"));
        // 超上限丢弃最旧（先授权的先丢）。
        for i in 0..AUTH_TRUSTED_MAX + 4 {
            cfg.record_trusted_auth(&format!("h{i}"), &format!("u{i}"), i as u64);
        }
        assert_eq!(cfg.trusted_auth.len(), AUTH_TRUSTED_MAX);
        assert_eq!(cfg.trusted_user_for("h0"), None, "最旧记录应被丢弃");
        let last = (AUTH_TRUSTED_MAX + 3).to_string();
        assert_eq!(cfg.trusted_auth.last().unwrap().device, format!("h{last}"));
        // 清除后回到空列表。
        cfg.clear_trusted_auth();
        assert!(cfg.trusted_auth.is_empty());
    }

    #[test]
    fn theme_default_auto_and_roundtrip() {
        // v0.4.8：旧配置 JSON 无 theme 字段 → serde 缺省 Auto（跟随系统亮暗）。
        assert_eq!(Config::default().theme, ThemeChoice::Auto);
        let legacy = r#"{"device_name":"x","port":48010,"role":"Dual","fps":30,"jpeg_quality":80}"#;
        let decoded: Config = serde_json::from_str(legacy).unwrap();
        assert_eq!(decoded.theme, ThemeChoice::Auto);
        // 显式选主题后 roundtrip 保持（设置页主题选择器数据源）。
        let cfg = Config { theme: ThemeChoice::Brand, ..Default::default() };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.theme, ThemeChoice::Brand);
        // 小写序列化（与其它枚举字段口径一致）。
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(json.contains(r#""theme":"brand""#), "theme 应小写序列化: {json}");
    }

    #[test]
    fn update_interval_min_clamp_and_default() {
        // 默认 360 分钟（6 小时）：分钟粒度替代 v0.5.0 前的 update_interval_hours。
        assert_eq!(Config::default().update_interval_min, 360);
        // 0 = 仅手动检查：钳制必须原样保留这个语义值，不能抬到 1。
        assert_eq!(clamp_update_interval_min(0), 0);
        // 最低间隔 1 分钟（用户规格下限）。
        assert_eq!(clamp_update_interval_min(1), 1);
        // 常规值透传。
        assert_eq!(clamp_update_interval_min(5), 5);
        assert_eq!(clamp_update_interval_min(1440), 1440);
        // 越界大值钳到 1 年（525600 分钟），防打爆轮询。
        assert_eq!(clamp_update_interval_min(4_000_000_000), 525_600);
        // roundtrip 保留分钟粒度（设置页周期下拉的数据源）。
        let cfg = Config { update_interval_min: 15, ..Default::default() };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.update_interval_min, 15);
    }

    #[test]
    fn language_roundtrip_and_legacy_default() {
        // R2 P1：默认 zh-CN；旧配置 JSON 无 language 字段 → serde 缺省 zh-CN。
        assert_eq!(Config::default().language, "zh-CN");
        let legacy = r#"{"device_name":"x","port":48010,"role":"Dual","fps":30,"jpeg_quality":80}"#;
        let decoded: Config = serde_json::from_str(legacy).unwrap();
        assert_eq!(decoded.language, "zh-CN");
        // 显式选英文后 roundtrip 保持（设置页语言下拉的数据源）。
        let cfg = Config { language: "en".into(), ..Default::default() };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.language, "en");
    }

    #[test]
    fn static_hosts_roundtrip_and_legacy_default_empty() {
        // F-DIS-003：默认空列表；旧配置 JSON 缺字段 → serde 缺省空。
        assert!(Config::default().static_hosts.is_empty());
        let legacy = r#"{"device_name":"x","port":48010,"role":"Dual","fps":30,"jpeg_quality":80}"#;
        let decoded: Config = serde_json::from_str(legacy).unwrap();
        assert!(decoded.static_hosts.is_empty());
        // 显式条目 roundtrip 保持（设置页静态主机列表数据源）。
        let cfg = Config {
            static_hosts: vec![StaticHost {
                name: "书房主机".into(),
                addr: "10.8.0.2".into(),
                port: 48010,
            }],
            ..Default::default()
        };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.static_hosts.len(), 1);
        assert_eq!(decoded.static_hosts[0].name, "书房主机");
        assert_eq!(decoded.static_hosts[0].addr, "10.8.0.2");
        assert_eq!(decoded.static_hosts[0].port, 48010);
    }

    #[test]
    fn parse_static_host_accepts_ip_domain_with_optional_port() {
        use crate::consts::DEFAULT_PORT;
        // 裸 IPv4：端口缺省 = 协议默认端口，名称 = 地址本身。
        let h = parse_static_host("10.8.0.2").unwrap();
        assert_eq!(h.addr, "10.8.0.2");
        assert_eq!(h.port, DEFAULT_PORT);
        assert_eq!(h.name, "10.8.0.2");
        // IPv4 + 自定义端口。
        let h = parse_static_host(" 192.168.31.7:5900 ").unwrap();
        assert_eq!(h.addr, "192.168.31.7");
        assert_eq!(h.port, 5900);
        // 域名（Tailscale/WireGuard 主机名场景）+ 端口。
        let h = parse_static_host("host.tailnet.ts.net:48010").unwrap();
        assert_eq!(h.addr, "host.tailnet.ts.net");
        assert_eq!(h.port, 48010);
        // 裸域名。
        let h = parse_static_host("living-pc").unwrap();
        assert_eq!(h.port, DEFAULT_PORT);
        // IPv6 字面量（含端口按最后一个冒号拆）。
        let h = parse_static_host("[::1]:6000").unwrap();
        assert_eq!(h.addr, "[::1]");
        assert_eq!(h.port, 6000);
    }

    #[test]
    fn parse_static_host_rejects_invalid_input() {
        // 空输入。
        assert!(parse_static_host("").is_err());
        assert!(parse_static_host("   ").is_err());
        // 只有端口段、地址为空。
        assert!(parse_static_host(":48010").is_err());
        // 端口超范围。
        assert!(parse_static_host("1.2.3.4:99999").is_err());
        assert!(parse_static_host("1.2.3.4:0").is_err());
        // URL / 路径 / 空格等非法字符。
        assert!(parse_static_host("http://1.2.3.4").is_err());
        assert!(parse_static_host("1.2.3.4/home").is_err());
        assert!(parse_static_host("my host").is_err());
    }

    #[test]
    fn add_remove_static_host_dedup_and_cap() {
        let mut cfg = Config::default();
        cfg.add_static_host(StaticHost {
            name: "书房".into(),
            addr: "10.8.0.2".into(),
            port: 48010,
        })
        .unwrap();
        // 同 addr:port 再加 → 刷新名称（去重，不产生重复条目）。
        cfg.add_static_host(StaticHost {
            name: "书房主机".into(),
            addr: "10.8.0.2".into(),
            port: 48010,
        })
        .unwrap();
        assert_eq!(cfg.static_hosts.len(), 1);
        assert_eq!(cfg.static_hosts[0].name, "书房主机");
        // 查找命中。
        assert_eq!(cfg.static_host_for("10.8.0.2", 48010).unwrap().name, "书房主机");
        assert!(cfg.static_host_for("10.8.0.2", 5900).is_none());
        // 删除幂等。
        cfg.remove_static_host("10.8.0.2", 48010);
        cfg.remove_static_host("10.8.0.2", 48010);
        assert!(cfg.static_hosts.is_empty());
        // 超上限拒绝且不静默丢条目。
        for i in 0..STATIC_HOSTS_MAX {
            cfg.add_static_host(StaticHost {
                name: format!("h{i}"),
                addr: format!("10.0.0.{i}"),
                port: 48010,
            })
            .unwrap();
        }
        assert_eq!(cfg.static_hosts.len(), STATIC_HOSTS_MAX);
        assert!(cfg
            .add_static_host(StaticHost {
                name: "extra".into(),
                addr: "10.0.0.99".into(),
                port: 48010,
            })
            .is_err());
        assert!(cfg.static_host_for("10.0.0.99", 48010).is_none());
    }
}
