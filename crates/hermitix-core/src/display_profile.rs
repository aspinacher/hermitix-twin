//! 双端独立显示配置（v0.14.0）：服务端与客户端各持一套，互不干扰。
//!
//! ## 为什么必须按方向分区
//!
//! 本软件的 `RoleMode::Dual` 是**默认值**——同一进程可以同时推流（服务端）
//! 与观看（客户端）。若两方向共用一套视频参数，会出现参数互相覆盖：
//!
//! - 主机把 `fps` 调成 60 用于编码，客户端解码也跟着变 60（本意是 30）
//! - 客户端选 1080p 观看，主机的编码输出被改小成 1080p
//! - 客户端要 HDR，主机被迫开 HDR 编码（哪怕本机屏是 SDR）
//! - 客户端要多屏，主机的采集范围被改
//!
//! 因此把显示配置拆成 `HostDisplay` / `ClientDisplay` 两个独立结构，
//! 各自序列化到配置 JSON 的独立键下（`host_display` / `client_display`），
//! **物理上不可能互相写坏**。
//!
//! ## 语义按方向解释
//!
//! 同一批字段名在两个方向含义不同：
//!
//! | 字段 | 服务端（HostDisplay） | 客户端（ClientDisplay） |
//! |---|---|---|
//! | `resolution` | 编码输出尺寸 | 请求的流尺寸（协商参考） |
//! | `fps` | 编码帧率上限 | 请求的帧率 |
//! | `hdr` | 虚拟显示器/编码是否 HDR | 是否接受 HDR 流 |
//! | `screens` | 恒单屏（VDD 只有一个） | 可多选（看主机哪几块屏） |

use serde::{Deserialize, Serialize};

/// 分辨率（像素）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolution {
    pub width: u32,
    pub height: u32,
}

impl Resolution {
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }
    /// 是否为合法分辨率（宽高均 > 0 且不超过 16384）。
    pub fn is_valid(self) -> bool {
        self.width > 0 && self.height > 0 && self.width <= 16384 && self.height <= 16384
    }
}

impl std::fmt::Display for Resolution {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}x{}", self.width, self.height)
    }
}

/// HDR 策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum HdrMode {
    /// 跟随源（默认）：源是 HDR 就 HDR，否则 SDR。
    #[default]
    Auto,
    /// 强制 SDR（兼容性最好，带宽最低）。
    Sdr,
    /// 强制 HDR（源不支持时回退 SDR 并告知用户）。
    Hdr,
}

impl HdrMode {
    /// 是否允许 HDR。
    pub fn allows_hdr(self) -> bool {
        matches!(self, HdrMode::Auto | HdrMode::Hdr)
    }
    /// 是否强制 HDR。
    pub fn requires_hdr(self) -> bool {
        matches!(self, HdrMode::Hdr)
    }
    /// 用户可读标签。
    pub fn label(self) -> &'static str {
        match self {
            HdrMode::Auto => "跟随源",
            HdrMode::Sdr => "强制 SDR",
            HdrMode::Hdr => "强制 HDR",
        }
    }
}

/// 屏幕选择。
///
/// 服务端只用 `Primary`（虚拟显示器只有一个）；客户端可用全部变体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ScreenSelection {
    /// 主屏幕（默认）。
    #[default]
    Primary,
    /// 指定单个屏幕（显示器索引）。
    Single(u32),
    /// 多个屏幕（显示器索引列表，去重后按升序）。
    Multiple(Vec<u32>),
    /// 全部屏幕。
    All,
}

impl ScreenSelection {
    /// 归一化：去重、排序、剔除非法索引。
    pub fn normalized(self) -> Self {
        match self {
            ScreenSelection::Multiple(v) => {
                let mut v: Vec<u32> = v.into_iter().collect();
                v.sort_unstable();
                v.dedup();
                match v.len() {
                    0 => ScreenSelection::Primary,
                    1 => ScreenSelection::Single(v[0]),
                    _ => ScreenSelection::Multiple(v),
                }
            }
            other => other,
        }
    }

    /// 是否要多屏。
    pub fn is_multi(self) -> bool {
        matches!(
            self.normalized(),
            ScreenSelection::Multiple(_) | ScreenSelection::All
        )
    }

    /// 解析为具体索引列表；`available` 是主机实际拥有的屏数。
    ///
    /// `Primary` → `[0]`；`All` → `0..available`；越界索引被剔除，
    /// 全被剔除时回退 `[0]`（绝不返回空——空列表会让客户端黑屏）。
    pub fn resolve(self, available: u32) -> Vec<u32> {
        let avail = available.max(1);
        let picked: Vec<u32> = match self.normalized() {
            ScreenSelection::Primary => vec![0],
            ScreenSelection::Single(i) => vec![i],
            ScreenSelection::Multiple(v) => v,
            ScreenSelection::All => (0..avail).collect(),
        };
        let mut out: Vec<u32> = picked.into_iter().filter(|&i| i < avail).collect();
        out.sort_unstable();
        out.dedup();
        if out.is_empty() {
            vec![0]
        } else {
            out
        }
    }

    /// 借用式归一化视图（不消费 self），供 label 等只读方法使用。
    fn normalized_ref(&self) -> ScreenSelection {
        self.clone().normalized()
    }

    /// 用户可读标签。
    pub fn label(&self) -> String {
        match self.normalized_ref() {
            ScreenSelection::Primary => "主屏幕".to_string(),
            ScreenSelection::Single(i) => format!("屏幕 {i}"),
            ScreenSelection::Multiple(v) => {
                let list: Vec<String> = v.iter().map(|i| i.to_string()).collect();
                format!("屏幕 {}", list.join(", "))
            }
            ScreenSelection::All => "全部屏幕".to_string(),
        }
    }
}

/// 一路显示配置。服务端与客户端各持一份。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayProfile {
    /// 分辨率；`None` = 原生（服务端=不缩放，客户端=跟随流）。
    #[serde(default)]
    pub resolution: Option<Resolution>,
    /// 帧率；`None` = 跟随源（服务端=按采集能力，客户端=跟随流）。
    #[serde(default)]
    pub fps: Option<u32>,
    /// HDR 策略。
    #[serde(default)]
    pub hdr: HdrMode,
    /// 屏幕选择。
    #[serde(default)]
    pub screens: ScreenSelection,
}

impl Default for DisplayProfile {
    fn default() -> Self {
        Self {
            resolution: None,
            fps: None,
            hdr: HdrMode::Auto,
            screens: ScreenSelection::Primary,
        }
    }
}

impl DisplayProfile {
    /// 归一化：清掉非法分辨率与非法帧率。
    pub fn normalized(mut self) -> Self {
        if let Some(r) = self.resolution {
            if !r.is_valid() {
                self.resolution = None;
            }
        }
        if let Some(f) = self.fps {
            // 合法帧率 1..=480；0 或超范围视为未设置。
            if f == 0 || f > 480 {
                self.fps = None;
            }
        }
        self.screens = self.screens.normalized();
        self
    }

    /// 取帧率，未设置时用 `fallback`。
    pub fn fps_or(&self, fallback: u32) -> u32 {
        self.fps.filter(|&f| f > 0 && f <= 480).unwrap_or(fallback)
    }
}

/// 服务端显示配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct HostDisplay {
    /// 显示参数。
    #[serde(default)]
    pub profile: DisplayProfile,
    /// 会话期间关闭物理屏幕（省电/防窥）。
    ///
    /// 注意：仅在虚拟显示器独立工作（`OnlyVdd`）时可用；扩展模式下关物理屏
    /// 可能导致采集源消失。运行时须检查拓扑并拒绝非法组合。
    #[serde(default)]
    pub blank_screen: bool,
}

/// 客户端显示配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ClientDisplay {
    /// 显示参数。
    #[serde(default)]
    pub profile: DisplayProfile,
    /// 客户端窗口模式（设计 §4.3：全屏/无边框/窗口）。
    #[serde(default)]
    pub window_mode: WindowMode,
}

/// 客户端窗口模式（设计 §4.3：全屏/无边框/窗口）。
///
/// v0.44.0 补齐：设计文档的 `ClientDisplayConfig.window_mode` 在实现里缺失（全库零命中），
/// 属「设计有、实现无」的缺口，按重构目标直接实现（不打补丁绕过）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum WindowMode {
    /// 全屏（独占）。
    Fullscreen,
    /// 无边框（覆盖任务栏之外的桌面，可 Alt+Tab）。
    Borderless,
    /// 普通窗口（默认）。
    #[default]
    Window,
}

impl WindowMode {
    /// 给人看的一句话（设置页与状态栏同源，避免两处措辞漂移）。
    pub fn label(self) -> &'static str {
        match self {
            Self::Fullscreen => "全屏",
            Self::Borderless => "无边框",
            Self::Window => "窗口",
        }
    }

    /// 该模式是否独占桌面（全屏独占；无边框与窗口都不独占）。
    pub fn is_exclusive(self) -> bool {
        matches!(self, Self::Fullscreen)
    }
}

/// 参数耦合关系：哪些参数在两端之间必须同步。
///
/// ## 为什么要同步
///
/// 有些参数虽然分存两侧，但**语义上是一份约定**：客户端要 60fps，服务端
/// 也必须按 60fps 编码，否则要么浪费带宽（服务端 60 客户端只看 30），
/// 要么卡顿（服务端 30 客户端等 60）。这类参数在保存时需要双向同步。
///
/// 而另一些参数天然只属于一侧（如服务端的 `blank_screen`、
/// 客户端的多屏选择），同步它们反而是错的。
///
/// ## 同步方向
///
/// ```text
/// 用户在【服务端设置页】改 fps=60
///   → 保存时把 client_display.profile.fps 也设为 60
///   → 该客户端下次连接即按 60 请求
///
/// 用户在【客户端设置页】改 fps=30
///   → 保存时把 host_display.profile.fps 也设为 30
///   → 本机推流也按 30 编码
/// ```
///
/// 注意：这只解决**本机双角色**（`RoleMode::Dual`）下的自洽问题。
/// 跨机器（本机服务端 vs 另一台客户端）的同步靠**握手协商**完成，
/// 不靠配置文件同步。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoupledParam {
    /// 分辨率：两端必须一致，否则缩放/letterbox。
    Resolution,
    /// 帧率：两端必须一致，否则浪费带宽或卡顿。
    Fps,
    /// HDR：两端必须一致，否则色调映射错误。
    Hdr,
}

impl CoupledParam {
    /// 所有耦合参数。
    pub const ALL: [CoupledParam; 3] = [
        CoupledParam::Resolution,
        CoupledParam::Fps,
        CoupledParam::Hdr,
    ];

    /// 用户可读名称。
    pub fn label(self) -> &'static str {
        match self {
            CoupledParam::Resolution => "分辨率",
            CoupledParam::Fps => "帧率",
            CoupledParam::Hdr => "HDR",
        }
    }
}

/// 同步来源：用户在哪一侧改的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncSource {
    /// 在服务端设置页修改 → 同步到客户端配置。
    Host,
    /// 在客户端设置页修改 → 同步到服务端配置。
    Client,
}

/// 同步结果：记录实际改了什么，供 UI 提示「已同步 N 项」。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncReport {
    /// 被同步的参数（去重）。
    pub synced: Vec<CoupledParam>,
}

impl SyncReport {
    /// 是否发生了同步。
    pub fn any(&self) -> bool {
        !self.synced.is_empty()
    }
    /// 用户可读摘要。
    pub fn summary(&self) -> String {
        if self.synced.is_empty() {
            return String::new();
        }
        let names: Vec<&str> = self.synced.iter().map(|p| p.label()).collect();
        format!("已同步：{}", names.join("、"))
    }
}
/// 把客户端的屏幕选择解析成「主机应采集哪块屏」。
///
/// # 为什么需要这个函数
///
/// 客户端选「看主机哪块屏」是个**请求**，主机才是真正拥有那些屏的一方。
/// 因此需要一次裁决：客户端的意图 + 主机实际有几块屏 → 一个确定的索引。
///
/// # 已知限制（诚实口径）
///
/// `Multiple` / `All` 目前**退化为第一个有效索引**——真正的多路并行传输
/// （每屏一路独立编码）尚未实现。这不是Bug，是分期：先让「指定单屏」
/// 真正可用，多路留待后续。调用方应据此提示用户当前只播其中一块。
pub fn resolve_capture_monitor(selection: &ScreenSelection, available: u32) -> Option<u32> {
    let avail = available.max(1);
    let picked: Vec<u32> = match selection.normalized_ref() {
        ScreenSelection::Primary => vec![0],
        ScreenSelection::Single(i) => vec![i],
        ScreenSelection::Multiple(v) => v,
        ScreenSelection::All => (0..avail).collect(),
    };
    // 取第一个在范围内的；越界的客户意图不采信（回退主屏而不是报错）。
    picked.into_iter().find(|&i| i < avail).or(Some(0))
}

/// 客户端屏幕选择是否需要告知主机切换采集屏。
///
/// `Primary` 是双方默认（主机本来就推主屏）——此时不必发指令，
/// 少一次无谓的会话内重配。
pub fn screen_selection_needs_host_switch(selection: &ScreenSelection) -> bool {
    !matches!(selection.normalized_ref(), ScreenSelection::Primary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_primary_and_native() {
        let h = HostDisplay::default();
        assert_eq!(h.profile.screens, ScreenSelection::Primary);
        assert_eq!(h.profile.resolution, None);
        assert_eq!(h.profile.hdr, HdrMode::Auto);
        assert!(!h.blank_screen);

        let c = ClientDisplay::default();
        assert_eq!(c.profile.screens, ScreenSelection::Primary);
    }

    #[test]
    fn screen_selection_resolves_safely() {
        // Primary → [0]
        assert_eq!(ScreenSelection::Primary.resolve(3), vec![0]);
        // All → 全部
        assert_eq!(ScreenSelection::All.resolve(3), vec![0, 1, 2]);
        // 越界剔除
        assert_eq!(
            ScreenSelection::Multiple(vec![0, 5, 2]).resolve(3),
            vec![0, 2]
        );
        // 全越界回退 [0]（绝不返回空）
        assert_eq!(ScreenSelection::Multiple(vec![9]).resolve(3), vec![0]);
        // available=0 也回退 [0]
        assert_eq!(ScreenSelection::All.resolve(0), vec![0]);
    }

    #[test]
    fn screen_selection_normalizes() {
        // 去重排序
        assert_eq!(
            ScreenSelection::Multiple(vec![2, 0, 2, 1]).normalized(),
            ScreenSelection::Multiple(vec![0, 1, 2])
        );
        // 单元素降级为 Single
        assert_eq!(
            ScreenSelection::Multiple(vec![1]).normalized(),
            ScreenSelection::Single(1)
        );
        // 空降级为 Primary
        assert_eq!(
            ScreenSelection::Multiple(vec![]).normalized(),
            ScreenSelection::Primary
        );
    }

    #[test]
    fn hdr_mode_semantics() {
        assert!(HdrMode::Auto.allows_hdr());
        assert!(!HdrMode::Auto.requires_hdr());
        assert!(HdrMode::Hdr.allows_hdr());
        assert!(HdrMode::Hdr.requires_hdr());
        assert!(!HdrMode::Sdr.allows_hdr());
        assert!(!HdrMode::Sdr.requires_hdr());
    }

    #[test]
    fn profile_normalizes_invalid_values() {
        let p = DisplayProfile {
            resolution: Some(Resolution::new(0, 1080)),
            fps: Some(999),
            hdr: HdrMode::Auto,
            screens: ScreenSelection::Primary,
        }
        .normalized();
        assert_eq!(p.resolution, None, "宽 0 应被清掉");
        assert_eq!(p.fps, None, "999 fps 应被清掉");
    }

    #[test]
    fn fps_or_uses_fallback() {
        let mut p = DisplayProfile::default();
        assert_eq!(p.fps_or(30), 30);
        p.fps = Some(60);
        assert_eq!(p.fps_or(30), 60);
        p.fps = Some(0);
        assert_eq!(p.fps_or(30), 30);
    }

    #[test]
    fn host_and_client_are_independent() {
        // 这是本模块存在的根本理由：两方向配置物理隔离。
        let mut host = HostDisplay::default();
        host.profile.fps = Some(60);
        host.profile.screens = ScreenSelection::Primary;

        let mut client = ClientDisplay::default();
        client.profile.fps = Some(30);
        client.profile.screens = ScreenSelection::Multiple(vec![0, 1]);

        // 改客户端不影响服务端
        assert_eq!(host.profile.fps, Some(60));
        assert_eq!(client.profile.fps, Some(30));
        assert_eq!(host.profile.screens, ScreenSelection::Primary);
        assert!(client.profile.screens.is_multi());
    }

    #[test]
    fn json_roundtrip_keeps_directions_separate() {
        let host = HostDisplay {
            profile: DisplayProfile {
                resolution: Some(Resolution::new(1920, 1080)),
                fps: Some(60),
                hdr: HdrMode::Sdr,
                screens: ScreenSelection::Primary,
            },
            blank_screen: true,
        };
        let client = ClientDisplay {
            profile: DisplayProfile {
                resolution: Some(Resolution::new(2560, 1440)),
                fps: Some(30),
                hdr: HdrMode::Hdr,
                screens: ScreenSelection::Multiple(vec![0, 1]),
            },
            window_mode: WindowMode::Borderless,
        };
        let hj = serde_json::to_string(&host).unwrap();
        let cj = serde_json::to_string(&client).unwrap();
        let h2: HostDisplay = serde_json::from_str(&hj).unwrap();
        let c2: ClientDisplay = serde_json::from_str(&cj).unwrap();
        assert_eq!(host, h2);
        assert_eq!(client, c2);
        // 关键：两方向解码后仍各是各的
        assert_eq!(h2.profile.fps, Some(60));
        assert_eq!(c2.profile.fps, Some(30));
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        // 旧配置无这些字段时的行为：serde default 补齐。
        let h: HostDisplay = serde_json::from_str("{}").unwrap();
        assert_eq!(h, HostDisplay::default());
        let c: ClientDisplay = serde_json::from_str("{}").unwrap();
        assert_eq!(c, ClientDisplay::default());
    }

    #[test]
    fn resolution_validity_bounds() {
        assert!(Resolution::new(1920, 1080).is_valid());
        assert!(!Resolution::new(0, 1080).is_valid());
        assert!(!Resolution::new(1920, 0).is_valid());
        assert!(!Resolution::new(20000, 1080).is_valid());
    }

    #[test]
    fn resolve_capture_monitor_primary_is_zero() {
        assert_eq!(
            resolve_capture_monitor(&ScreenSelection::Primary, 3),
            Some(0)
        );
        // 主机一块屏也没有时仍回退 0（主机侧会再回退第一块）。
        assert_eq!(
            resolve_capture_monitor(&ScreenSelection::Primary, 0),
            Some(0)
        );
    }

    #[test]
    fn resolve_capture_monitor_honors_valid_single() {
        assert_eq!(
            resolve_capture_monitor(&ScreenSelection::Single(2), 3),
            Some(2)
        );
        assert_eq!(
            resolve_capture_monitor(&ScreenSelection::Single(0), 1),
            Some(0)
        );
        // 恰好等于块数-1 是合法的最后一屏
        assert_eq!(
            resolve_capture_monitor(&ScreenSelection::Single(2), 3),
            Some(2)
        );
    }

    #[test]
    fn resolve_capture_monitor_rejects_out_of_range() {
        // 越界不采信：回退主屏而不是把错误索引透传给主机。
        assert_eq!(
            resolve_capture_monitor(&ScreenSelection::Single(7), 3),
            Some(0)
        );
        assert_eq!(
            resolve_capture_monitor(&ScreenSelection::Single(3), 3),
            Some(0)
        );
    }

    #[test]
    fn resolve_capture_monitor_multi_takes_first_valid() {
        // **已知分期限制**：多选暂退化第一个有效索引。
        // 这里锁住该行为，避免日后无意改变语义而无据可查。
        assert_eq!(
            resolve_capture_monitor(&ScreenSelection::Multiple(vec![1, 2]), 3),
            Some(1),
            "多选暂取第一个有效屏（多路并行传输未实现）"
        );
        // 第一个越界时顺延到下一个有效的
        assert_eq!(
            resolve_capture_monitor(&ScreenSelection::Multiple(vec![5, 2]), 3),
            Some(2)
        );
        // 全越界回退主屏
        assert_eq!(
            resolve_capture_monitor(&ScreenSelection::Multiple(vec![9, 8]), 3),
            Some(0)
        );
    }

    #[test]
    fn resolve_capture_monitor_all_picks_first() {
        assert_eq!(resolve_capture_monitor(&ScreenSelection::All, 4), Some(0));
        // 无屏时也回退 0
        assert_eq!(resolve_capture_monitor(&ScreenSelection::All, 0), Some(0));
    }

    #[test]
    fn screen_selection_needs_host_switch_only_when_not_primary() {
        assert!(!screen_selection_needs_host_switch(
            &ScreenSelection::Primary
        ));
        // 单块屏时 Single(0) 归一化后仍是 Single——语义上就是「要看第 0 块」，
        // 与 Primary 等价但用户显式选了，仍算需要确认。
        assert!(screen_selection_needs_host_switch(
            &ScreenSelection::Single(1)
        ));
        assert!(screen_selection_needs_host_switch(
            &ScreenSelection::Multiple(vec![0, 1])
        ));
        assert!(screen_selection_needs_host_switch(&ScreenSelection::All));
        // 空 Multiple 归一化为 Primary → 不需要
        assert!(!screen_selection_needs_host_switch(
            &ScreenSelection::Multiple(vec![])
        ));
    }
}

#[cfg(test)]
mod window_mode_tests {
    use super::{ClientDisplay, WindowMode};
    use serde_json::json;

    // ===== 正例 =====

    #[test]
    fn default_is_window_and_labels_are_human() {
        assert_eq!(WindowMode::default(), WindowMode::Window);
        assert_eq!(WindowMode::Fullscreen.label(), "全屏");
        assert_eq!(WindowMode::Borderless.label(), "无边框");
        assert_eq!(WindowMode::Window.label(), "窗口");
    }

    #[test]
    fn three_modes_round_trip_through_config() {
        for m in [
            WindowMode::Fullscreen,
            WindowMode::Borderless,
            WindowMode::Window,
        ] {
            let cd = ClientDisplay {
                profile: Default::default(),
                window_mode: m,
            };
            let back: ClientDisplay =
                serde_json::from_str(&serde_json::to_string(&cd).unwrap()).unwrap();
            assert_eq!(back.window_mode, m);
        }
    }

    #[test]
    fn kebab_case_wire_format() {
        assert_eq!(
            serde_json::to_string(&WindowMode::Fullscreen).unwrap(),
            r#""fullscreen""#
        );
        assert_eq!(
            serde_json::to_string(&WindowMode::Borderless).unwrap(),
            r#""borderless""#
        );
    }

    #[test]
    fn only_fullscreen_is_exclusive() {
        assert!(WindowMode::Fullscreen.is_exclusive());
        assert!(!WindowMode::Borderless.is_exclusive());
        assert!(!WindowMode::Window.is_exclusive());
    }

    // ===== 反例 =====

    /// 配置缺 window_mode 字段（旧配置文件）→ 必须回落默认，不能解析失败。
    #[test]
    fn missing_field_falls_back_to_default() {
        let back: ClientDisplay = serde_json::from_value(json!({})).unwrap();
        assert_eq!(back.window_mode, WindowMode::Window);
    }

    /// 未知取值必须**报错**，不静默改写（与「绝不静默降级」同一立场）。
    #[test]
    fn unknown_variant_is_an_error_not_silent_default() {
        let e = serde_json::from_value::<WindowMode>(json!("maximized"));
        assert!(e.is_err(), "未知枚举值必须拒绝， got: {e:?}");
    }

    /// 反例：把数字当模式也必须是错误（类型没错过）。
    #[test]
    fn number_instead_of_string_is_an_error() {
        assert!(serde_json::from_value::<WindowMode>(json!(3)).is_err());
    }
}
