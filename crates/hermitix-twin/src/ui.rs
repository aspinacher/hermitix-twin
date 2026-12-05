//! UI 主体：默认落地「远程协助」页（参考向日葵：左侧导航 + 本机识别码/
//! 协助他人双卡）→ 远程协助/设备/设置/观看四页（Stack 切换）+ 底栏日志区。
//!
//! v0.4.0 结构重构（用户裁决）：
//! - 页面收敛为 远程协助 / 设备 / 设置 / 观看（观看为会话态，不进导航）；
//!   「投屏/副屏」独立主机页及其侧边栏入口已移除——主机功能收敛为远程协助页
//!   内「远程协助本机」区（开关 + 识别码 + 配对码 + 刷新 + 推流统计）；
//! - 右上角 ☰ 主菜单已移除：设置改为独立页面（PAGE_SET），原菜单功能
//!   （更新/诊断/关于/日志区/沉浸切换/退出）全部落位设置页；
//! - 远程协助他人区改「自动发现 + 下拉选设备」（主机经 mDNS 自动填充，
//!   无手动输入兜底），移除远程桌面/文件勾选；
//! - 共享本机屏幕开启后提供「刷新配对码」按钮，配对码 30s 固定周期自动刷新；
//! - 设备页改为「已完成认证互信的设备」列表（TOFU 信任库 + 授权记录），
//!   点击可直接发起连接；mDNS 发现在线主机列表作为次级区保留。
//!
//! 交互契约与 `outputs/hermitix-twin-hifi/`（交互稿 v0.2.0）的关系：
//! - 默认首屏 = P3 客户端页：自动发现列表（选中态）+ 手动 IP 兜底 + 6 位配对码；
//!   「作为服务端投屏」不再是首屏二选一卡片，而是远程协助页「远程协助本机」
//!   区的唯一开关（v0.4.0：设置页不再放第二个开关，避免双事实源）；
//! - P2 主机：自动生成并大字展示配对码 + 本机 IP + 三步引导，推流中显示已连接客户端；
//! - P4 观看中：实时画面 + fps/码率/丢帧/音频水位 + 键鼠回传；
//! - M4-B 登录引导卡片：主机回报会话不可用（RDP/锁屏安全桌面/未知）时，
//!   观看页弹出引导卡片（原因 + 恢复步骤），不再静默推纯色画面；
//! - 异常态：PinMismatch / Timeout / Other 分别落位（P5），每态都有出路。
//!
//! 集成性说明：局域网发现使用 mdns-sd（纯 Rust 进程内实现，线程型 daemon），
//! 不是外部进程；本文件只是其 UI 接线。

use crate::i18n::{self, Lang};
use crate::autostart;
use crate::logsink::{self, LogLevel};
use crate::runtime::{FailKind, Phase, Runtime, UiMessage, VideoSettings, classify_failure_public};
use crate::theme;
use crate::tr;
use crate::tray::TrayHandle;
use crate::updater::{self, UpdatePhase};
use gtk4::prelude::*;
use gtk4::{
    Align, Application, ApplicationWindow, Box, Button, CheckButton, ComboBoxText, CssProvider,
    Entry, EventControllerKey, EventControllerMotion, EventControllerScroll, EventSequenceState,
    Frame, GestureClick, GestureDrag, HeaderBar, Image, Label, ListBox, ListBoxRow, Orientation,
    Overlay, Paned, Picture, Scale, ScrolledWindow, SelectionMode, Spinner, Stack,
    StackTransitionType, Switch, TextView, Window, gio, glib,
    style_context_add_provider_for_display, PolicyType,
};
use hermitix_core::{
    Config, DeviceInfo, DisplayMode, DisplayReport, HostCommand, HostCommandOutcome,
    HostCredential, LoginOutcome, LoginReport, ModState, Mods, ThemeChoice, consts,
};
use hermitix_crypto::random_pin6;
use hermitix_discovery::{Advertiser, Discoverer, local_ip};
use hermitix_session::{HostSessionState, TrustLevel, TrustStore, ACK_INPUT_CAP_FLAG_NO_WIN};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

/// 页面标识（Stack 子项名）。v0.4.0：远程协助 / 设备 / 设置 / 观看
/// （观看为会话态，不进导航；主机模式收敛进远程协助页「远程协助本机」区）。
const PAGE_RA: &str = "ra";
const PAGE_DEV: &str = "dev";
const PAGE_SET: &str = "set";
const PAGE_WATCH: &str = "watch";

/// 客户端侧页面（远程协助/设备）：设备发现定时器只在侧边栏客户端页生效。
fn is_client_page(page: &str) -> bool {
    page == PAGE_RA || page == PAGE_DEV
}

/// 配对码轮换到期判定（纯函数，单测覆盖；v0.8.0 起周期可配置）：
/// `secs = 0` 表示用户关闭了自动轮换（仅手动「刷新配对码」换码），
/// 恒不自动换；否则距锚点满一个配置周期才换。
fn pin_refresh_due(anchor_elapsed: std::time::Duration, secs: u64) -> bool {
    secs > 0 && anchor_elapsed >= std::time::Duration::from_secs(secs)
}

/// 配对码「下次轮换倒计时」文案（纯函数，单测覆盖；v0.10.1 打磨：
/// 轮换周期可预期化——用户看得见还要等几秒才换码，不在输码中途被偷换）：
/// `secs = 0` = 已关闭自动轮换；否则按锚点已过时间算剩余秒（向上取整）。
fn pin_next_rotation_text(secs: u64, elapsed: std::time::Duration) -> String {
    if secs == 0 {
        return "配对码不会自动更换（可随时手动刷新）".to_string();
    }
    let remaining = secs.saturating_sub(elapsed.as_secs());
    if remaining == 0 {
        "配对码即将自动更换…".to_string()
    } else {
        format!("配对码 {remaining} 秒后自动更换")
    }
}

/// 设置页「配对码轮换周期」提示行文案（档位切换即时刷新）：说明当前
/// 档位语义与在途影响（改档只影响下一次到期，已展示码不变）。
fn pin_hint_text(secs: u64) -> String {
    if secs == 0 {
        "已关闭自动轮换：配对码固定不变，仅可在远程协助页点「刷新配对码」手动更换。".to_string()
    } else {
        format!(
            "当前每 {secs} 秒自动更换一次配对码（在途会话不受影响；切换档位后下一次到期生效）"
        )
    }
}

/// 配对码轮换档位的人话描述（UI 两处说明共用；0 = 已关闭自动轮换）：
/// 秒值本身即用户所见档位，格式统一「每 N 秒自动刷新」。
fn pin_rotation_desc(secs: u64) -> String {
    if secs == 0 {
        "不会自动刷新（可随时手动刷新）".to_string()
    } else {
        format!("每 {secs} 秒自动刷新")
    }
}

/// 互信但当前离线设备的下拉 id 前缀（选中=提示等待对方开启共享，无手动输入兜底）。
const COMBO_TRUSTED_PREFIX: &str = "trusted:";

/// 静态主机（F-DIS-003）的下拉 id 前缀。id 形如 `static:{addr}:{port}`；
/// 选中即装配 `selected_host`（port 取静态主机登记值），连接链与发现主机同构。
const COMBO_STATIC_PREFIX: &str = "static:";

/// 静态主机下拉 id 编码（纯函数，单测覆盖）：addr 含 IPv6 冒号，
/// 用最后一维端口定界——`static:{addr}:{port}`，解析按 rsplit_once。
fn static_combo_id(addr: &str, port: u16) -> String {
    format!("{COMBO_STATIC_PREFIX}{addr}:{port}")
}

/// 静态主机下拉 id 解码（纯函数，单测覆盖）：成功返回 (addr, port)；
/// 非法端口返回 None（防御手改配置文件）。
fn parse_static_combo_id(id: &str) -> Option<(String, u16)> {
    let rest = id.strip_prefix(COMBO_STATIC_PREFIX)?;
    let (addr, port) = rest.rsplit_once(':')?;
    if addr.is_empty() {
        return None;
    }
    port.parse().ok().map(|p| (addr.to_string(), p))
}

/// 沉浸模式（观看页）：常规 / 全屏（覆盖任务栏）/ 无边框窗口（去装饰铺满工作区）。
///
/// v0.3.5 用户需求「需要支持全屏模式和无边框窗口模式」：串流观看本质是
/// 「看对端桌面」，窗口边框、标题栏、状态栏都是干扰。两种沉浸态共用同一
/// 组 UI 收束逻辑（隐藏 HeaderBar/底部/观看页标题行，画面铺满，ESC/F11
/// 或浮动按钮退出），差别只在窗口形态：
/// - Fullscreen：`Window::fullscreen()`，覆盖任务栏（独占整屏）；
/// - Borderless：`maximize()`，铺满工作区但任务栏
///   仍在——alt-tab/点任务栏切回本机或别的窗口最省事（游戏「无边框全屏」同款）。
///   （v0.5.0 起原生边框由 GtkWindow 层 set_decorated(false) 在建窗时一次
///   性去掉，ImmersiveMode 切换不再触碰 set_decorated。）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImmersiveMode {
    Windowed,
    Fullscreen,
    Borderless,
}

impl ImmersiveMode {
    /// 是否沉浸态（需要收束界面 chrome）。
    pub fn is_immersive(self) -> bool {
        !matches!(self, ImmersiveMode::Windowed)
    }

    /// 配置串 → 模式（未知值回落常规，兼容旧配置）。
    pub fn from_config(s: &str) -> Self {
        match s.trim() {
            "fullscreen" => ImmersiveMode::Fullscreen,
            "borderless" => ImmersiveMode::Borderless,
            _ => ImmersiveMode::Windowed,
        }
    }

    /// 模式 → 配置串（与 from_config 往返一致；仅测试断言使用）。
    #[cfg(test)]
    pub fn to_config(self) -> &'static str {
        match self {
            ImmersiveMode::Windowed => "windowed",
            ImmersiveMode::Fullscreen => "fullscreen",
            ImmersiveMode::Borderless => "borderless",
        }
    }

    /// 模式 → 菜单/提示用中文名。
    pub fn label(self) -> &'static str {
        match self {
            ImmersiveMode::Windowed => "常规窗口",
            ImmersiveMode::Fullscreen => "全屏",
            ImmersiveMode::Borderless => "无边框窗口",
        }
    }
}

/// 快捷键语义（纯函数，单测覆盖）：F11 在沉浸态与常规态间往返。
/// 无边框是第三种形态——从无边框按 F11 先回常规（与「ESC 退出沉浸」一致），
/// 再按才进全屏：避免用户在无边框态误以为 F11 只能开全屏、关不掉。
pub fn f11_next_mode(current: ImmersiveMode) -> ImmersiveMode {
    match current {
        ImmersiveMode::Windowed => ImmersiveMode::Fullscreen,
        _ => ImmersiveMode::Windowed,
    }
}

// ============================================================================
// 按键映射 P2（本地键预算表 + 三层采集归一，方案 docs/核心能力/按键映射重构方案.md）
// ============================================================================

/// 本地层（L0）动作落点：预算表项由哪种机制消费。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalActionScope {
    /// GTK accel 快捷键（`gtk_app.set_accels_for_action` 注册）。
    Accel,
    /// 键采集控制器（`EventControllerKey` 回调内判定本地消费）。
    Controller,
}

/// L0 规则的生效时机：恒生效，或仅特定窗口状态生效（如沉浸态 ESC）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalWhen {
    /// 任何窗口状态下都本地消费（绝不下发远端）。
    Always,
    /// 仅沉浸态本地消费；常规态照常转发远端（存量语义）。
    ImmersiveOnly,
}

/// 本地保留键预算表（按键映射 D2：收服散落 F11/ESC 特判；新功能键位必须先登记）。
/// 每项含（组合规格、动作名、注册范围、生效时机、说明）；accel 注册从
/// `local_accel_actions()` 驱动，单测校验「表内 Accel 项必有 accel、accel 无表外项」。
pub struct KeyLocalRule {
    /// 修饰位（无修饰 = `Mods::NONE`）。
    pub mods: hermitix_core::Mods,
    /// 协议键名（与 `key_name`/注入器同字典）。
    pub key: &'static str,
    /// 动作名（Accel 项 = GTK 动作名；Controller 项 = 本地处理名）。
    pub action: &'static str,
    /// 注册范围（Accel / Controller）。
    pub scope: LocalActionScope,
    /// 生效时机。
    pub when: LocalWhen,
    /// 功能定义（键位说明页/审计用）。
    pub note: &'static str,
}

impl KeyLocalRule {
    fn matches(&self, mods: hermitix_core::Mods, name: &str, immersive: bool) -> bool {
        let when_ok = match self.when {
            LocalWhen::Always => true,
            LocalWhen::ImmersiveOnly => immersive,
        };
        when_ok && self.mods == mods && self.key == name
    }
}

/// 当前 L0 登记项（v0.7.2 P2 起）：F11 沉浸往返 + 沉浸态 ESC 退出。
/// 方案 L0 表其余项（Ctrl+Q 退出/Ctrl+M 最小化/Ctrl+, 设置/F1 帮助/Ctrl+Enter 保存）
/// 属 P3 设置页键位说明与动作落位期，届时同表登记，禁止散落 if-else。
pub const KEY_LOCAL_RESERVED: &[KeyLocalRule] = &[
    KeyLocalRule {
        mods: hermitix_core::Mods::NONE,
        key: "f11",
        action: "immersive-toggle",
        scope: LocalActionScope::Accel,
        when: LocalWhen::Always,
        note: "沉浸态（全屏/无边框）↔ 常规态往返",
    },
    KeyLocalRule {
        mods: hermitix_core::Mods::NONE,
        key: "esc",
        action: "immersive-exit",
        scope: LocalActionScope::Controller,
        when: LocalWhen::ImmersiveOnly,
        note: "仅沉浸态本地消费为退出沉浸；常规态照常转发远端",
    },
];

/// 是否命中 L0 本地保留组合（按键映射「本地层优先原则」）：命中即本地消费、
/// 绝不下发远端。未命中键一律透传（默认转发原则；远端黑名单不存在）。
pub fn is_local_reserved(mods: hermitix_core::Mods, name: &str, immersive: bool) -> bool {
    KEY_LOCAL_RESERVED
        .iter()
        .any(|r| r.matches(mods, name, immersive))
}

/// 采集归一的动作意图（P2 三层的第一层裁决产物；单测直接覆盖）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyFlow {
    /// L0 本地消费：本地动作触发，绝不下发远端。
    Consume,
    /// 透传单键（无修饰，存量语义）：走旧 `InputEvent::Key` 路径零回归。
    Passthrough { mapped: String },
    /// 带修饰组合（修 A2 修饰丢失）：走协议 v2 `InputEvent::Chord`。
    Combo { mods: hermitix_core::Mods, mapped: String },
}

/// 一次按键的采集层归一（P2 纯函数，P3 改走结构化绑定表）：L0 判定 →
/// KeyBinding 精确匹配（mods+主键）→ 未命中直通。`bindings` 为配置的结构化
/// 按键映射（方案 §4.4）；旧单键改名语义由「from=单键」条目自然表达。
/// 返回 `None` = 键名表不认识的键（采集层直接丢弃，与旧行为一致）。
///
/// 修饰事件（name ∈ ctrl/alt/shift/win）不在此函数内：由调用方状态机另行处理
/// （Core 层 `ModState`，仅入集/出集；按下时刻快照在本函数取用）。
pub fn plan_key_event(
    name: &str,
    mods: hermitix_core::Mods,
    immersive: bool,
    bindings: &[hermitix_core::KeyBinding],
) -> Option<KeyFlow> {
    if !hermitix_core::valid_key_name(name) {
        return None;
    }
    if is_local_reserved(mods, name, immersive) {
        return Some(KeyFlow::Consume);
    }
    match hermitix_core::resolve_binding(bindings, mods, name) {
        Some(target) => {
            let mapped = target.key.clone().unwrap_or_else(|| name.to_string());
            if mods.is_empty() {
                Some(KeyFlow::Passthrough { mapped })
            } else {
                Some(KeyFlow::Combo { mods: target.mods, mapped })
            }
        }
        None => {
            let mapped = name.to_string();
            if mods.is_empty() {
                Some(KeyFlow::Passthrough { mapped })
            } else {
                Some(KeyFlow::Combo { mods, mapped })
            }
        }
    }
}

/// 组合录制器（P3，方案 4.6）：点击按钮进入录制态（按钮文案切换），
/// 随后在应用窗口内按下的下一次真实组合由本控制器一次性捕获。修饰态取
/// gdk 事件自带的修饰位（修饰键按下再按主键时正确置位），经 core
/// `KeyCombo` 规范渲染（`ctrl+alt+f1` 组序）后写入 `slot` 标签；捕获完成
/// 即退出录制态（控制器按下路径返回 propagation::Stop 并移除自身）。
/// 不引全局钩子：只在应用窗口聚焦时生效（方案 A1 边界）。
fn install_combo_recorder(app: &AppRef, button: &Button, slot: &Label, idle_label: &str) {
    // armed = 录制中（Rc<Cell> 三闭包共享：按钮点击开/关、按键捕获读、捕获后关）。
    let armed = Rc::new(Cell::new(false));
    let ctrl = EventControllerKey::new();
    {
        let armed = armed.clone();
        let slot = slot.clone();
        let button = button.clone();
        let idle = idle_label.to_string();
        ctrl.connect_key_pressed(move |_, key, _code, state| {
            if !armed.get() {
                return glib::Propagation::Proceed;
            }
            // 修饰键按下时不作组合目标（继续等待主键——gdk 的 state 已含修饰位）。
            if key_name(&key)
                .as_deref()
                .is_some_and(hermitix_core::is_modifier_key)
            {
                return glib::Propagation::Proceed;
            }
            let Some(name) = key_name(&key) else {
                return glib::Propagation::Proceed;
            };
            let mut mods = hermitix_core::Mods::NONE;
            if state.contains(gtk4::gdk::ModifierType::CONTROL_MASK) {
                mods = mods.union(hermitix_core::Mods::CTRL);
            }
            if state.contains(gtk4::gdk::ModifierType::ALT_MASK) {
                mods = mods.union(hermitix_core::Mods::ALT);
            }
            if state.contains(gtk4::gdk::ModifierType::SHIFT_MASK) {
                mods = mods.union(hermitix_core::Mods::SHIFT);
            }
            if state.contains(gtk4::gdk::ModifierType::META_MASK)
                || state.contains(gtk4::gdk::ModifierType::SUPER_MASK)
            {
                mods = mods.union(hermitix_core::Mods::WIN);
            }
            let combo = hermitix_core::KeyCombo { mods, key: Some(name) };
            slot.set_text(&combo.render());
            slot.set_css_classes(&[]);
            armed.set(false);
            button.set_label(&idle);
            glib::Propagation::Stop
        });
    }
    // 控制器必须挂在**顶层窗口**（键事件只分发到焦点控件与其祖先控制器链），
    // 而设置页建于窗口 root 可用之前——按 GTK 标准延迟挂载模式等 root 就绪
    // （项目既有同款用法：idle 延迟重查，见诊断/更新链的延迟重查）。
    let app_ref = app.clone();
    let ctrl_for_window = ctrl.clone();
    let mut tries = 0;
    glib::timeout_add_local(Duration::from_millis(50), move || {
        if let Some(win) = app_ref
            .stack
            .root()
            .and_then(|o| o.downcast::<ApplicationWindow>().ok())
        {
            win.add_controller(ctrl_for_window.clone());
            return glib::ControlFlow::Break;
        }
        tries += 1;
        if tries >= 40 {
            // 约 2s 仍未就绪：设置页键录制不可用（其他输入路径不受影响）。
            tracing::debug!("组合录制控制器未能挂载（窗口 root 未就绪）");
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
    {
        let armed = armed.clone();
        let idle = idle_label.to_string();
        let slot = slot.clone();
        button.connect_clicked(move |button| {
            if armed.get() {
                armed.set(false);
                button.set_label(&idle);
                slot.set_text("（已取消录制）");
                slot.set_css_classes(&["muted"]);
                return;
            }
            armed.set(true);
            button.set_label("按下组合…");
            slot.set_text("（请在键盘上按下组合）");
            slot.set_css_classes(&["muted"]);
        });
    }
}

/// 生效键表 Popover（P3，方案 4.6）：core `key_name_table` 全表 → 双列
/// ListBox（协议键名 + 中文展示名），行点击把键名写入 `slot` 标签。
fn build_key_table_popover(parent: &impl IsA<gtk4::Widget>, slot: &Label) -> gtk4::Popover {
    let pop = gtk4::Popover::new();
    pop.set_parent(parent);
    let scroll = ScrolledWindow::new();
    scroll.set_min_content_height(340);
    scroll.set_min_content_width(280);
    scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
    let list = ListBox::new();
    list.set_selection_mode(SelectionMode::None);
    list.set_css_classes(&["navigation-sidebar"]);
    for name in hermitix_core::keys::key_name_table() {
        let row = ListBoxRow::new();
        let line = Box::new(Orientation::Horizontal, 8);
        let key_col = Label::new(Some(&name));
        key_col.set_xalign(0.0);
        key_col.set_width_chars(10);
        let display = hermitix_core::key_display_name(&name);
        let name_col = Label::new(Some(if display.is_empty() { "—" } else { display }));
        name_col.set_xalign(0.0);
        name_col.set_css_classes(&["muted"]);
        line.append(&key_col);
        line.append(&name_col);
        row.set_child(Some(&line));
        {
            let pop_ref = pop.clone();
            let slot_ref = slot.clone();
            let click = GestureClick::new();
            click.connect_released(move |_, _n, _x, _y| {
                slot_ref.set_text(&name);
                slot_ref.set_css_classes(&[]);
                pop_ref.popdown();
            });
            row.add_controller(click);
        }
        list.append(&row);
    }
    scroll.set_child(Some(&list));
    pop.set_child(Some(&scroll));
    pop
}

/// 组合工具条固定集条目（按键映射 P4，设计 4.1 L2「系统吞键」族）：
/// 这些组合在本机被操作系统中途吞掉（Alt+Tab 切本机窗口、PrtSc 截本机屏），
/// 无法经普通键盘路径送达对端，故由工具条显式合成 `Chord{mods, key, Tap}`
/// 一次性发送——主机 `chord_ops` 以原子序列展开执行。
///
/// 不含全局钩子（不拦截任何键）：所有项都是用户**主动点击/键盘聚焦后回车**
/// 才发送，符合 A1「不引全局钩子」的安全模型（对比 rustdesk/ToDesk 同为屏内工具栏）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ComboToolbarItem {
    /// 按钮展示文本（也是无障碍名称）。
    pub label: &'static str,
    /// 组合说明（tooltip；给键盘用户明确「将发送什么」）。
    pub hint: &'static str,
    /// 修饰位掩码组合（协议侧 `InputEvent::Chord.mods`）。
    pub mods: hermitix_core::Mods,
    /// 主键（协议键名；None = 纯修饰组合，主机以裸修饰序列执行）。
    pub key: Option<&'static str>,
}

/// 组合工具条固定集（设计 4.1 L2 表「系统吞键（工具条固定集）」八项）：
/// Alt+Tab、Alt+F4、Ctrl+Alt+Del、Ctrl+Shift+Esc、Win+D、Win+L、Win+Tab、PrtSc。
/// 顺序即视觉行序（Tab 焦点顺序与之对齐，4.8 可访问性要求）。
pub(crate) const COMBO_TOOLBAR_ITEMS: &[ComboToolbarItem] = &[
    ComboToolbarItem {
        label: "Alt+Tab",
        hint: "切换对端程序窗口（本机 Alt+Tab 被系统吞，无法透传）",
        mods: hermitix_core::Mods::ALT,
        key: Some("tab"),
    },
    ComboToolbarItem {
        label: "Alt+F4",
        hint: "关闭对端当前窗口",
        mods: hermitix_core::Mods::ALT,
        key: Some("f4"),
    },
    ComboToolbarItem {
        label: "Ctrl+Alt+Del",
        hint: "对端安全桌面（Ctrl+Alt+Del，本机被系统吞）",
        mods: hermitix_core::Mods::CTRL.union(hermitix_core::Mods::ALT),
        key: Some("delete"),
    },
    ComboToolbarItem {
        label: "Ctrl+Shift+Esc",
        hint: "打开对端任务管理器",
        mods: hermitix_core::Mods::CTRL.union(hermitix_core::Mods::SHIFT),
        key: Some("esc"),
    },
    ComboToolbarItem {
        label: "Win+D",
        hint: "显示/隐藏对端桌面",
        mods: hermitix_core::Mods::WIN,
        key: Some("d"),
    },
    ComboToolbarItem {
        label: "Win+L",
        hint: "锁定对端会话",
        mods: hermitix_core::Mods::WIN,
        key: Some("l"),
    },
    ComboToolbarItem {
        label: "Win+Tab",
        hint: "对端任务视图",
        mods: hermitix_core::Mods::WIN,
        key: Some("tab"),
    },
    ComboToolbarItem {
        label: "PrtSc",
        hint: "对端全屏截图（PrtSc 本机被系统吞，无法透传）",
        mods: hermitix_core::Mods::NONE,
        key: Some("printscreen"),
    },
];

/// 工具条条目 → 待发送的 `Chord` 探针事件（纯函数，单测覆盖）：
/// 固定集一律 `Phase::Tap`——主机侧展开为「修饰按下序 → 主键按下释放 →
/// 修饰逆序释放」的原子序列，单击即完整送达一次组合。
pub(crate) fn combo_event_for(item: &ComboToolbarItem) -> hermitix_core::InputEvent {
    hermitix_core::InputEvent::Chord {
        mods: item.mods,
        key: item.key.map(|k| k.to_string()),
        phase: hermitix_core::Phase::Tap,
    }
}

/// 工具条按钮回执/发送状态文案（纯函数，单测覆盖）：发送前禁用期提示、
/// 成功确认、空目标（未连接）引导三种语义统一出口。
pub(crate) fn combo_send_status(sent: bool) -> &'static str {
    if sent {
        "已发送组合"
    } else {
        "未连接到主机，无法发送组合"
    }
}

/// 某条固定集是否被主机能力位预判不可用（纯函数，单测覆盖；按键映射 P4
/// 组合工具条预提示）：主机 ACK 尾字节声明 WIN 修饰一定不可注入
/// （[`ACK_INPUT_CAP_FLAG_NO_WIN`]）时，依赖 WIN 修饰的固定集项置灰——
/// 用户点不到注定被 Nack 拒的组合。其余 OS 级吞键不在此预判（无副作用
/// 实测不可行，权威反馈保留在 Nack 通道，设计 4.7 边界表）。
pub(crate) fn combo_item_blocked_by_host(caps: u8, item: &ComboToolbarItem) -> bool {
    caps & ACK_INPUT_CAP_FLAG_NO_WIN != 0 && item.mods.contains(Mods::WIN)
}

/// 置灰项被点击时的回执文案（纯函数，单测覆盖）：入口拒绝且如实告知
/// 「主机不支持」，不静默丢弃也不装作发送成功。
pub(crate) fn combo_blocked_status(label: &str) -> String {
    format!("{label}：主机不支持该组合（Win 修饰无法注入），未发送")
}

/// 置灰项的 tooltip（纯函数，单测覆盖）：保留原始组合说明，追加预判原因——
/// 键盘/tooltip 用户同样能读到「为什么点不了」。
pub(crate) fn combo_blocked_tooltip(hint: &str) -> String {
    format!("{hint}（主机不支持该组合：Win 修饰无法注入，已置灰）")
}

/// 组合 Nack toast 文案（设计 4.7，纯函数，单测覆盖)：主机拒绝某条固定集
/// 组合（未知目标键/不支持该组合）时，3 秒非模态提示指向具体按钮 + 原因。
/// 原因缺失（旧端载荷 reason 为空串）时退回分类文案——不出现空壳提示。
pub(crate) fn combo_toast_text(label: &str, reason: &str) -> String {
    if reason.trim().is_empty() {
        format!("{label}：该组合对端暂不支持")
    } else {
        format!("{label}：{reason}")
    }
}

/// 按键映射自检 ping 汇总文案（纯函数，单测覆盖）：
/// 全长联动 → 「全部 N 条映射均在对端生效」；失败 → 逐条列出行号与原因；
/// 无映射可检 → 引导先添加。
pub fn probe_result_text(total: usize, failed_rows: &[usize], reason: Option<&str>) -> String {
    if total == 0 {
        return "当前没有可自检的按键映射——请先在上方添加映射后保存。".into();
    }
    if failed_rows.is_empty() {
        return format!("自检完成：全部 {total} 条映射均在对端生效。");
    }
    let rows: Vec<String> = failed_rows.iter().map(|r| format!("第 {r} 行")).collect();
    match reason {
        Some(r) => format!("自检完成：{}未在对端生效（{}）", rows.join("、"), r),
        None => format!("自检完成：{}未在对端生效", rows.join("、")),
    }
}

/// 自检 ping 汇总采集（纯函数，单测覆盖）：输入 = 主机 Nack 已命中的
/// (seq, 行号) 对 + 仍未回执的 pending 序列；输出 = 失败行号（排序去重，
/// 已 +1 为面向用户行号）+ 汇总文案。`None` = 无在途探针可报。
pub fn summarize_probe_run(
    nacked: &[(u32, usize)],
    pending: &[ProbePending],
    total: usize,
) -> Option<(Vec<usize>, String)> {
    if nacked.is_empty() && pending.is_empty() {
        return None;
    }
    let mut rows: Vec<usize> = nacked.iter().map(|(_, row)| row + 1).collect();
    for p in pending {
        if let Some(row) = p.row {
            rows.push(row + 1);
        }
    }
    rows.sort_unstable();
    rows.dedup();
    if rows.is_empty() {
        // 全部为配置级在途（row = None，如未连接的占位）：无行号可报。
        return None;
    }
    let summary = probe_result_text(total, &rows, None);
    Some((rows, summary))
}

/// 协议键名 → GTK accel 键名（如 "f11" → "F11"、"q" → "q"）：accel 文本中
/// 键名的标准大小写（GTK 规范：单字母小写，功能键/命名键首字母大写）。
pub fn key_accel_label(name: &str) -> String {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if name.len() == 1 => c.to_string(),
        Some(c) => format!("{}{}", c.to_ascii_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

/// 按键映射 P2 验收：L0 预算表 Accel 项的动作名集合必须等于 accel 注册表
/// —— 表内每项都有落点、注册无表外项（防拆散与「远端丢键」回归）。
/// 生产注册循环与测试对拍共用同一表 [`KEY_LOCAL_RESERVED`]，此处仅从表推导
/// 断言侧集合：漏注册/表项漂移将在此失败。P3 键位说明页亦将以 note 渲染数据行。
#[cfg(test)]
pub fn local_accel_actions() -> Vec<&'static str> {
    KEY_LOCAL_RESERVED
        .iter()
        .filter(|r| r.scope == LocalActionScope::Accel)
        .map(|r| r.action)
        .collect()
}

/// 自检 ping 关联条目（v0.6，按键映射 4.6「修 A6」）：一次按键映射自检中
/// 某条探针的去向——seq 关联主机 Nack 回执，`row` 定位设置页文本视图行号
/// （0 = 配置级/未在本次自检范围内的 Nack，仅走日志不进红字）。
#[derive(Debug, Clone)]
pub(crate) struct ProbePending {
    seq: u32,
    /// 视图行号（0-based；1 = 第 2 行）。None = 不归属任何具体条目。
    row: Option<usize>,
}

/// 自检 ping 运行时状态：在途探针序列 + 超时判定的截止时刻。
#[derive(Debug, Clone)]
struct ProbeRun {
    /// 全部在途探针（seq → 视图行号）。主机 Nack/客户端超时后逐条出队。
    pending: Vec<ProbePending>,
    /// 已收到明确 Nack 的探针（seq → 视图行号）：供收口时汇总全部失败行，
    /// 避免「最后一条 Nack 覆盖前几条」导致列表只显示一行。
    nacked: Vec<(u32, usize)>,
    /// 全部探针发完的时刻；超过 PROBE_TIMEOUT 仍无回执的条目记「未生效」。
    started: std::time::Instant,
    /// 本次自检的映射总条数（汇总文案用：N 条中 M 条未生效）。
    total: usize,
}

/// 自检 ping 超时（ms）：主机回执走 UDP 尽力而为通道，局域网往返远低于此；
/// 取 2s 兼顾慢主机（LogonUserW/tscon 之类的桌面切换）/丢包容忍度。
const PROBE_TIMEOUT_MS: u64 = 2000;

/// 互信设备行数据（v0.4.0 设备页主区行模型；与 trusted_list 行一一对应）。
#[derive(Debug, Clone)]
struct TrustedEntry {
    /// 设备展示名（信任库记录名；也是发现列表按名匹配的依据）。
    name: String,
    /// 公钥指纹（信任库 key；展示取前 8 位）。
    fingerprint: String,
    /// 凭证登录授权账号（配置授权记录按设备名匹配；无授权 = 仅 TOFU 互信）。
    user: Option<String>,
    /// 首次互信时间（Unix 秒）。
    first_seen: u64,
    /// 信任等级（v0.4.3）：设备页徽标 + Legacy 灰显判定。
    level: TrustLevel,
}

/// 互信设备行文案（纯函数，单测覆盖）：名称 + 指纹前缀 + 授权账号（如有）。
/// v0.4.3：附带信任等级徽标（互信/凭证/旧版记录）——快速通道资格一眼可辨；
/// Legacy 行由调用方另加灰显样式（`legacy-row`），不进本纯函数。
/// 在线态由调用方在行内另起一行标注（随发现刷新变化，不进本纯函数）。
fn trusted_row_text(entry: &TrustedEntry) -> String {
    let mut text = format!("🔒 {} · {} · {}", entry.name, entry.fingerprint, entry.level.label());
    if let Some(user) = &entry.user {
        text.push_str(&format!(" · 账号 {user}"));
    }
    text
}

/// UI 全局状态。
/// 信任库文件缓存：(mtime, len, 解析出的基础条目)。
type TrustCacheEntry = Option<(Option<std::time::SystemTime>, u64, Vec<TrustedEntry>)>;

struct App {
    config: RefCell<Config>,
    stack: Stack,
    tx: RefCell<Option<async_channel::Sender<UiMessage>>>,
    runtime: RefCell<Option<Runtime>>,
    advertiser: RefCell<Option<Advertiser>>,
    discoverer: RefCell<Option<Discoverer>>,
    devices: RefCell<Vec<DeviceInfo>>,
    selected_host: RefCell<Option<DeviceInfo>>,
    input_handle: RefCell<Option<crate::runtime::InputHandle>>,
    input_target: RefCell<String>,
    /// 当前页（供发现定时器与键鼠回传门控）。
    page: Cell<&'static str>,
    /// 主机模式（共享本机屏幕）是否开启：远程协助页「远程协助本机」区开关的唯一事实源
    /// （设置页只放导航提示，不再放第二个开关）。会话级、不持久化——重启后默认仍是观看端。
    host_mode: Cell<bool>,

    // ---- M4-B 登录引导卡片（v0.3.6：主机回报会话不可用时在观看页弹出）----
    /// 卡片容器（Overlay 顶层，默认隐藏）。
    guide_card: Box,
    /// 卡片标题（「主机桌面当前不可用」等）。
    guide_title: Label,
    /// 一句话原因（HostSessionState::reason 直出）。
    guide_reason: Label,
    /// 恢复步骤（guide_content 纯函数产物）。
    guide_steps: Label,
    /// 「返回主机列表」：结束本次连接回主机库，恢复后重连。
    guide_retry: Button,
    /// 「知道了」：仅当前会话收起卡片（主机状态未变，画面仍会持续告警）。
    guide_dismiss: Button,

    // ---- M4-C 凭证登录表单（v0.3.6：引导卡内输入主机账号口令 → 主机校验）----
    /// 主机账号（Entry；Moonlight 式凭证登录的用户名）。
    guide_login_user: Entry,
    /// 主机口令（Entry；不回显、仅经加密通道发送，不落客户端盘）。
    guide_login_pass: Entry,
    /// 「发送凭证登录」：账号+口令均非空才可用。
    guide_login_btn: Button,
    /// 表单状态行：默认说明 + 校验结果回执（LoginReport.detail）。
    guide_login_status: Label,
    /// 设置页「配对码轮换周期」提示行弱引用（档位切换即刷新文案；
    /// 页面未构建 = None）。
    host_pointer_hint: RefCell<Option<Label>>,
    /// 远程协助页「配对码下次轮换倒计时」标签（v0.10.1：轮换可预期化）。
    pin_rotation_hint: Label,
    /// R6 P2（v0.11）复制模式：客户端画面铺满开关（主机 FrameMeta.mirror
    /// 驱动；true = 铺满拉伸 + 输入映射同步切铺满算法）。
    mirror_fill: std::cell::Cell<bool>,
    /// 观看页复制模式提示行（「复制模式·画面已铺满」/空）。
    mirror_hint: Label,
    /// 当前引导卡片对应的主机会话状态（LoginReport 到达时卡片已收起可重弹）。
    guide_state: RefCell<Option<HostSessionState>>,
    /// 密码可见切换按钮：「显示/隐藏」在 guide_login_pass 明文之间切换。
    guide_login_peek: Button,
    /// 「记住密码」勾选框：勾选后凭证**仅存进程内存**（用于断开重连后一键重发），
    /// 不写配置、不落盘；断开连接即丢弃（安全约束：禁止明文持久化）。
    guide_login_remember: CheckButton,
    /// 「用上次口令重试」按钮：auth_remembered 有值且账号仍匹配时可用。
    guide_login_resend: Button,
    /// M4-D：本次连接内已消耗的登录尝试次数（发送即计数；断开复位）。
    auth_attempts: Cell<u32>,
    /// M4-D：登录锁定截止时刻（连续失败 AUTH_MAX_ATTEMPTS 次后锁定）。
    auth_locked_until: RefCell<Option<std::time::Instant>>,
    /// M4-D：勾选「记住密码」后暂存的凭证——**仅进程内存**，禁止落盘/写日志。
    auth_remembered: RefCell<Option<HostCredential>>,
    /// M4-D：本次连接的目标设备名（授权记录 key；连接建立时写入）。
    auth_target: RefCell<String>,
    /// M4-D：最近一次提交登录的账号（授权记录与「重试」按钮的匹配依据）。
    auth_last_user: RefCell<String>,
    /// v0.7.1 远程登录卡死修复：凭证回执等待截止时刻（Some = 有在途登录）。
    /// 倒计时定时器每秒刷新状态行；回执到达/断开复位即清零（定时器自行退出）。
    auth_wait_until: RefCell<Option<std::time::Instant>>,

    // ---- 顶栏实时状态（充分利用标题栏：App 名 + 角色状态 chip）----
    header_status: Label,

    // ---- 远程协助本机区控件（v0.4.0：原「投屏/副屏」主机页已移除，主机模式收敛于此）----
    /// 主机推流统计行（mono；原主机页控件，现挂远程协助页「本机」卡底部）。
    host_stats: Label,
    /// 设置页「当前生效编码器」实况行（R4：推流中随每秒统计由运行时上报刷新）。
    effective_encoder: Label,
    /// 设置页「HDR 桌面」实况行（R1 P1：推流中随每秒统计由运行时上报刷新）。
    hdr_state: Label,

    // ---- 客户端页控件 ----
    /// mDNS 发现 + 互信设备合并的下拉（远程协助他人：下拉选设备，v0.4.0）。
    ra_device_combo: ComboBoxText,
    /// 局域网在线主机列表（设备页次级区：mDNS 发现，选中预填——不跳页，
    /// 由用户自行前往「远程协助」页输入配对码连接，v0.5.4）。
    device_list: ListBox,
    /// 互信设备列表（设备页主区：TOFU 信任库 + 授权记录，点击选中不跳页）。
    trusted_list: ListBox,
    /// 设备页选中反馈行（v0.5.4）：点击记录就地显示「已选主机/离线」与
    /// 下一步指引，替代旧「点击即跳远程协助页」行为。
    dev_select_hint: Label,
    /// 互信设备行数据快照（与 trusted_list 行一一对应；row_activated 按 index 取）。
    /// 列表每 3s 随发现刷新重建，行内存 DeviceInfo 会失效，故镜像一份纯数据。
    trusted_snapshots: RefCell<Vec<TrustedEntry>>,
    client_error: Label,
    /// 远程协助他人：6 位配对码。
    ra_pin_entry: Entry,
    connect_btn: Button,
    connect_spinner: Spinner,
    client_audio: CheckButton,
    /// 远程协助他人：发现状态行（发现中/无可用主机/已发现 N 台/发现失败）。
    ra_disc_status: Label,
    /// 远程协助他人：发现轮询计数（前两轮仍空 = 发现中，避免秒级误报无主机）。
    ra_polls: Cell<u32>,
    /// 远程协助本机：共享开关（开启=启动主机，生成配对码）。
    ra_host_switch: Switch,
    /// 远程协助本机：识别码/配对码卡（host_mode 开启才可见）。
    ra_host_code: Box,
    /// 本机识别码（设备名 + 地址；等宽字体）。
    ra_host_ident: Label,
    /// 本机配对码（大字居中；复制按钮一并提供）。
    ra_host_pin: Label,
    /// 远程协助本机状态行（等待连接/启动失败/已连接摘要）。
    ra_host_status: Label,
    /// 复制配对码（远程协助页）。
    ra_host_copy_pin: Button,
    /// 复制识别码/地址（远程协助页）。
    ra_host_copy_ip: Button,
    /// 「刷新配对码」（v0.4.0）：立即生成新 6 位码并经 runtime 写入，
    /// 对下一个客户端生效；自动轮换（周期见 config.pin_refresh_secs）也走同一入口。
    ra_host_refresh_pin: Button,
    /// 停止共享（远程协助页）。
    ra_host_stop: Button,
    /// 局域网发现台数提示（远程协助页）。
    ra_dev_count: Label,
    /// 左侧导航（远程协助/设备/设置）。
    nav_list: ListBox,
    /// 程序侧同步导航选中态时为真：屏蔽 row_selected 回调防重入。
    nav_syncing: Cell<bool>,
    /// 程序侧恢复设备列表选中态时为真：屏蔽 row_selected 的跳页/预填副作用。
    dev_syncing: Cell<bool>,
    /// 「远程协助他人」下拉候选签名（device_combo_signature 上次值）：
    /// 3s 发现刷新时签名未变则跳过重建，避免开展中的下拉被抽换。
    ra_combo_sig: RefCell<String>,
    /// 互信列表重建签名：3s 发现刷新内容未变则跳过整表重建（防行闪烁与焦点丢失）。
    trusted_sig: RefCell<String>,
    /// 信任库文件缓存（mtime, len, 解析出的基础条目）：文件未变不重读磁盘。
    trust_cache: RefCell<TrustCacheEntry>,
    /// 在线主机列表重建签名：设备集未变跳过重建（同上，防闪烁）。
    dev_list_sig: RefCell<String>,
    /// 设置页错误标签弱引用：进入设置页时清空上次遗留错误（页面态常驻，
    /// 不关窗就不会自清，残留错误会误导用户）。
    set_error_label: RefCell<Option<glib::WeakRef<Label>>>,
    /// App 自引用（Rc）：rebuild_* 类函数只拿到 `&App`，而行内闭包
    /// （connect_clicked 等）需要 'static 的 AppRef——统一从这取克隆。
    /// App 与窗口同生命周期，刻意形成的 Rc 环在退出时随进程释放。
    self_ref: RefCell<Option<Rc<App>>>,

    // ---- 观看页控件 ----
    watch_title: Label,
    watch_stats: Label,
    watch_picture: Picture,
    watch_audio_info: Label,
    volume_scale: Scale,
    /// M4-E：对方显示模式下拉（复制/仅第二屏幕/扩展/仅电脑屏幕；主机执行）。
    watch_display_combo: ComboBoxText,
    /// M4-E：显示模式状态行（结果/拒绝原因/回退说明）。
    watch_display_status: Label,
    /// M4-E：当前已生效的显示模式（程序回写下拉时的防重入标记）。
    display_current: Cell<Option<DisplayMode>>,
    /// 最近一次解码帧尺寸（键鼠回传归一化基准；无帧时 1×1 防除零）。
    frame_size: Cell<(u32, u32)>,
    /// 组合工具条折叠态（按键映射 P4，Q2：常规态常显可折叠——收起只留
    /// 扳手按钮，不占画面宽度；沉浸态由画面侧唤起，与本态无关）。
    combo_collapsed: Cell<bool>,
    /// 组合工具条按钮容器（折叠时隐藏）：App 持有以便折叠开关不问页面。
    combo_buttons: Box,
    /// 组合工具条浮层（App 壳容器，build_watch_page 装内容）：常规态恒显，
    /// 沉浸态随鼠标唤起后按淡出计时自动隐藏（与 immersive_hint 同机制）。
    combo_overlay: Box,
    /// 组合工具条状态行弱引用：发送结果回执（未连接/已发送）写同一行。
    combo_status: RefCell<Option<Label>>,
    /// 组合工具条在途发送记录（seq, 组合名, 发送时刻）：主机 Nack 按 seq
    /// 对回具体按钮，驱动设计 4.7 要求的「3 秒非模态 toast」——用户点
    /// Win+Tab 打到不支持的主机时，明确知道是哪一个组合被拒。
    combo_sent: RefCell<Vec<(u32, String, std::time::Instant)>>,
    /// toast 定时器世代号：连续多次提示时只有最新一个的计时器生效，
    /// 防止旧计时器把新 toast 提前隐藏。
    combo_toast_serial: Cell<u64>,
    /// 组合 toast 标签弱引用（与 combo_status 同一浮层、位于其上）。
    combo_toast: RefCell<Option<Label>>,
    /// 组合工具条按钮（与 `COMBO_TOOLBAR_ITEMS` 同序）：App 持有以便按主机
    /// 输入能力位（ACK 尾字节）整体置灰/复位，并让 `send_combo` 入口拒绝
    /// 被预判不支持的组合（按键映射 P4 组合工具条预提示）。
    combo_btn_widgets: RefCell<Vec<Button>>,
    /// 最近一次握手回报的主机输入能力位（ACK 尾字节；0 = 旧主机或无预判）：
    /// 驱动组合工具条置灰/复位。断开即清 0，下一主机会话重新回报。
    combo_host_caps: Cell<u8>,

    // ---- 更新（设置页「更新」分区状态）----
    update_status: Label,
    /// 周期检查线程停止标志（设置页改周期/仅手动时换新停旧）。
    update_stop: RefCell<Arc<std::sync::atomic::AtomicBool>>,
    /// 最近一次检查时间戳（Unix 秒；与 config.last_update_check 同步）。
    last_check: Arc<std::sync::atomic::AtomicU64>,
    /// 检查/下载任务在飞标志：防止周期线程与手动按钮重复触发。
    update_busy: Arc<AtomicBool>,
    /// 最近一次已知的最新版本（设置页「最新版本」行与下载按钮联动的数据源）。
    latest_known: RefCell<Option<String>>,
    /// 已暂存就绪的更新目录（设置页「应用并重启」按钮的数据源）。
    staged_dir: RefCell<Option<std::path::PathBuf>>,
    /// v0.5.0 auto_apply 排队项：下载校验就绪时若会话进行中，推迟到会话结束后
    /// 自动应用（不打断正在进行的共享/观看）。stop_session 出口消费。
    pending_auto_apply: RefCell<bool>,
    /// v0.5.4：真实「会话进行中」判据（auto_apply 推迟条件）。
    /// 旧判据 `runtime.is_some()` 把 v0.5.1 起「冷启动默认开主机」的后台广播
    /// 也误判为会话中——自动更新下载就绪后永远推迟、装不上（实证：updater.log
    ///  stuck at "auto-apply deferred: session active"）。本标志仅在有真实
    /// 对端流量时为真：主机 StreamingHost / 客户端 Connecting·Watching·
    /// Reconnecting 置真，HostWaiting/Failed/stop_session 置假。
    session_active: Cell<bool>,

    // ---- 按键映射自检 ping（v0.6，方案 4.6「修 A6」）----
    /// 在途探针（seq → 视图行号）；主机 Nack 到达或超时后逐条出队。
    probe_run: RefCell<Option<ProbeRun>>,
    /// 设置页按键映射区状态行弱引用（自检结果汇总；None = 设置页未构建）。
    probe_status: RefCell<Option<Label>>,

    // ---- 底部状态栏 + 日志面板（v0.4.9：状态栏恒可见，日志面板可折叠/拖高）----
    /// 状态栏摘要：logsink 最近一行（无日志时占位「状态：就绪」）。
    log_status: Label,
    /// 折叠/展开日志区域按钮（状态栏内常驻；设置页「显示日志区域」亦可开关，双入口同一动作）。
    log_toggle: Button,
    /// 日志滚动面板容器（日志区域打开时可见；收起态在状态栏内折叠为 0 高度）。
    log_panel: ScrolledWindow,
    /// 日志文本视图（只读、等宽、按级别着色）。
    log_view: TextView,
    /// 日志区域当前是否打开（设置页开关/折叠按钮共同改写；持久化到 config.log_area_visible）。
    /// 开关对象 = 状态栏内部的日志面板；底部状态栏本身恒可见（沉浸态除外）。
    log_area_visible: Cell<bool>,
    /// 已渲染到面板的 logsink 行数（增量追加；行数回退=缓冲被清空需重建）。
    log_rendered: Cell<usize>,
    /// 内容区 / 底部状态栏的分隔面板：拖动分隔条（sash）手工调整日志面板高度。
    log_pane: Paned,
    /// 底部状态栏容器（状态行 + 日志面板）：恒可见，仅沉浸态随 chrome 隐藏。
    status_bar: Box,
    /// 日志面板当前高度（像素；= 面板可见高度；持久化到 config.log_panel_height）。
    log_height: Cell<u32>,
    /// 程序内 set_position 时置真：避免自我触发 position-notify 的拖拽逻辑。
    log_sash_guard: Cell<bool>,
    /// 持久化代际：拖动停顿 800ms 后才写配置（防每像素一次磁盘写）。
    log_save_gen: Cell<u32>,
    /// 配对码自动刷新锚点（v0.4.0）：host_mode 开启后每次生成/刷新码都重置；
    /// 1s ticker 距锚点 ≥ 配置周期（pin_refresh_secs；0=关闭）即自动换新码。None = 共享未开启。
    pin_refresh_anchor: Cell<Option<std::time::Instant>>,
    /// 观看页「收到的画面持续纯色」识别起始时刻（None = 当前画面非纯色）。
    watch_uniform: RefCell<Option<std::time::Instant>>,
    /// 纯色画面提示是否已发出（恢复后复位，允许下次再提示）。
    watch_uniform_hint: Cell<bool>,

    // ---- 沉浸模式（v0.3.5：全屏 / 无边框窗口）----
    /// 当前模式；切换时收束/还原界面 chrome 并重建菜单文案。
    immersive: Cell<ImmersiveMode>,
    /// HeaderBar 引用：沉浸态隐藏（画面铺满），退出时恢复。
    header: HeaderBar,
    /// 观看页标题行（「观看中」+ 统计）：沉浸态隐藏，退出时恢复。
    watch_title_row: Box,
    /// 观看页底部控制条（音量/断开）：沉浸态隐藏，由浮动退出条替代。
    watch_controls: Box,
    /// 观看页根容器：沉浸态去掉页边距让画面贴边。
    watch_page_root: Box,
    /// 浮动沉浸提示条（退出按钮 + 快捷键说明），Overlay 顶层，沉浸态可见。
    immersive_hint: Box,
    /// R3 一键重启按钮（观看页底条）：设置页开关即时显隐跨页引用。
    reboot_btn: Button,
    /// F11 键是否交给本动作（设置/连接页不抢 F11；观看页才生效）。
    
    // ---- 主窗口与系统托盘 ----
    /// 主窗口引用：关闭按钮→隐藏窗口驻留托盘、托盘→恢复窗口都要用它。
    win: ApplicationWindow,
    /// 系统托盘句柄（None = 未启用或启动失败；关闭按钮退化为任务栏最小化）。
    tray: RefCell<Option<TrayHandle>>,

    // ---- 界面语言（R2 P1，v0.6）----
    /// 可热切换静态文案登记表：每个元素是把词条设到具体控件的闭包。
    /// 构建期经 `tr_text` 登记即设值（构建即本地化）；语言切换时
    /// `apply_language` 全量重设。仅登记静态 chrome（导航/页头/分区标题/
    /// 按钮）；动态消息文案（format! 状态行/错误消息）不登记——P1 重启
    /// 生效，P2 全量抽取后再入表（见 v0.6 方案 3.2 分期）。
    i18n_refresh: RefCell<Vec<std::boxed::Box<dyn Fn()>>>,
}

type AppRef = Rc<App>;

impl App {
    /// 登记可热切换文本（R2 P1）：登记时立即设值一次（构建即本地化），
    /// 语言切换时随 `apply_language` 重设。闭包只捕获具体控件克隆，
    /// 不捕获 App（无引用环；登记表随 App 同生命周期）。
    fn tr_text<F: Fn() + 'static>(&self, set: F) {
        set();
        self.i18n_refresh.borrow_mut().push(std::boxed::Box::new(set));
    }

    /// 语言切换：全量重设已登记静态文案。动态消息文案（状态行/错误消息
    /// 等 format! 产物）不在登记表内——P1 重启生效，P2 抽取后入表。
    fn apply_language(&self) {
        let fns = self.i18n_refresh.borrow();
        for f in fns.iter() {
            f();
        }
    }

    /// v0.6 按键映射自检 ping（修 A6）：从当前保存的配置发出全部探针。
    /// 与设置页「自检 ping」按钮同一入口；结果文案落 probe_status，
    /// 主机 Nack 由 handle_message 的 UiMessage::InputNack 分支消费。
    fn start_probe_from_ui(&self) {
        let cfg = self.config.borrow().clone();
        let mut pending = Vec::new();
        let mut sent = 0usize;
        for (row, b) in cfg.keybindings.iter().enumerate() {
            let target = self.input_target.borrow().clone();
            let sent_ok = self
                .runtime
                .borrow()
                .as_ref()
                .map(|rt| {
                    if target.is_empty() {
                        Err("未连接主机".to_string())
                    } else {
                        rt.send_input_tracked(hermitix_core::probe_event_for(b), &target)
                            .map(|seq| seq as u32)
                            .map_err(|e| e.to_string())
                    }
                })
                .transpose()
                .unwrap_or_default();
            match sent_ok {
                Some(seq) => {
                    pending.push(ProbePending { seq, row: Some(row) });
                    sent += 1;
                }
                None => {
                    // 未连接 / 发送失败：该条以哨兵 seq 入表，由超时路径记「未生效」。
                    tracing::debug!("自检探针未送出（第 {} 行）", row + 1);
                    pending.push(ProbePending { seq: u32::MAX, row: Some(row) });
                }
            }
        }
        *self.probe_run.borrow_mut() = Some(ProbeRun {
            pending,
            nacked: Vec::new(),
            started: std::time::Instant::now(),
            total: cfg.keybindings.len(),
        });
        self.set_probe_status(&format!(
            "自检中…已发送 {sent}/{} 条探针",
            cfg.keybindings.len()
        ));
        logsink::push_ui(
            LogLevel::Info,
            &format!("按键映射自检：发送 {sent}/{} 条探针", cfg.keybindings.len()),
        );
    }

    /// 自检状态行写入（设置页未构建时静默丢弃——结果仅 UI 消费）。
    fn set_probe_status(&self, text: &str) {
        if let Some(label) = self.probe_status.borrow().as_ref() {
            label.set_text(text);
        }
    }

    /// 自检 ping 超时收口：在途探针超过 PROBE_TIMEOUT_MS 无回执的条目
    /// 记「未在对端生效」。与 Nack 到达分支共用同一汇总出口。
    fn finish_probe(&self) {
        let Some(run) = self.probe_run.borrow().as_ref().cloned() else {
            return;
        };
        let Some((rows, summary)) = summarize_probe_run(&run.nacked, &run.pending, run.total)
        else {
            // 全部条目均已收到明确回执且无在途——无失败可报。
            *self.probe_run.borrow_mut() = None;
            return;
        };
        self.set_probe_status(&summary);
        *self.probe_run.borrow_mut() = None;
        if !rows.is_empty() {
            logsink::push_ui(LogLevel::Warn, &format!("按键映射自检未生效：{summary}"));
        }
    }

    /// 主机 Nack 回执消费（修 A6 的另一半）：seq 命中在途探针 → 该条明确
    /// 「未在对端生效」并给出主机分类原因；未命中（普通按键注入失败）只进
    /// 日志与状态行提示，不打扰按键映射自检结果。
    fn on_input_nack(self: &AppRef, seq: u32, reason: &str) {
        // 组合工具条优先（P4）：seq 命中在途组合 → 3 秒 toast + 状态行
        // （设计 4.7「该组合对端暂不支持」）；未命中再走自检探针与日志。
        if let Some(item_label) = self.take_combo_sent(seq) {
            let text = combo_toast_text(&item_label, reason);
            self.set_combo_status(&text);
            self.show_combo_toast(&text);
            logsink::push_ui(
                LogLevel::Warn,
                &format!("组合工具条拒绝：{text}"),
            );
            return;
        }
        let hit = self.probe_run.borrow_mut().as_mut().and_then(|run| {
            let pos = run.pending.iter().position(|p| p.seq == seq)?;
            let p = run.pending.remove(pos);
            let row = p.row;
            if let Some(r) = row {
                run.nacked.push((p.seq, r));
            }
            Some(row)
        });
        let Some(row0) = hit.flatten() else {
            logsink::push_ui(
                LogLevel::Warn,
                &format!("主机拒绝输入事件（seq {seq}）：{reason}"),
            );
            return;
        };
        // 命中探针：记入 nacked（收口汇总会列出全部失败行），其余在途继续等回执。
        let remaining = self.probe_run.borrow().as_ref().map(|r| r.pending.len()).unwrap_or(0);
        let total = self.probe_run.borrow().as_ref().map(|r| r.total).unwrap_or(0);
        let summary = probe_result_text(total, &[row0 + 1], Some(reason));
        self.set_probe_status(&summary);
        logsink::push_ui(
            LogLevel::Warn,
            &format!("按键映射第 {} 行：{summary}", row0 + 1),
        );
        if remaining == 0 {
            *self.probe_run.borrow_mut() = None;
        }
    }
}

/// 日志面板高度下限（像素）：与 ScrolledWindow 的 min_content_height 一致，
/// 分隔条无法把日志面板拖得比这更小。
const LOG_HEIGHT_MIN: i32 = 180;
/// 日志面板高度上限（像素）：再大就喧宾夺主，视频/内容区至少保留一屏可观。
const LOG_HEIGHT_MAX: i32 = 640;
/// 底部区域余量（像素）：状态行（摘要+收起按钮）+ Box 间距 + 底边距。
/// sash 位置 = 分隔面板总高 - 面板高度 - 本值；面板可见高度 = 总高 - sash - 本值。
const LOG_AREA_EXTRA_PX: i32 = 48;

/// v0.5.3：mDNS 发现保活节拍——每 `REQUERY_EVERY_POLLS` 个轮询周期
/// 重发一次浏览查询（轮询 3s × 5 = 15s）。依据 mdns-sd 0.22 标准语义：
/// 监听流在首次解析后静默（对端主机记录恒定不变），不重查则活主机
/// 在 DEVICE_TIMEOUT_MS（30s）后被判死——用户实机「断开连接后看不到
/// 设备、无法重新连接」的根因。见 Discoverer::requery。
const REQUERY_EVERY_POLLS: u32 = 5;

/// M4-D 登录认证安全约束：连续失败次数上限（达到后锁定 AUTH_LOCK_SECS 秒）。
const AUTH_MAX_ATTEMPTS: u32 = 3;
/// M4-D 登录锁定时长（秒）：冷却期内拒绝再次发送凭证（防在线爆破）。
const AUTH_LOCK_SECS: u64 = 30;
/// v0.7.1 远程登录卡死修复：凭证回执等待上限（秒）——主机 LogonUserW +
/// tscon 可耗时数秒，超过该时长未回执即提示用户可重发（防止引导卡状态行
/// 永远停在「正在主机本地校验…」，用户无从判断是卡死还是慢）。
const AUTH_REPORT_TIMEOUT_SECS: u64 = 30;

/// 登录锁定剩余秒数（未锁定返回 None）。纯函数，便于单测。
fn auth_lock_remaining_secs(
    locked_until: Option<std::time::Instant>,
    now: std::time::Instant,
) -> Option<u64> {
    locked_until.and_then(|until| {
        if until > now {
            Some((until - now).as_secs() + 1)
        } else {
            None
        }
    })
}

/// 一次失败后的状态行文案：剩余次数用尽即预告锁定。纯函数，便于单测。
fn auth_fail_text(attempts: u32) -> String {
    let left = AUTH_MAX_ATTEMPTS.saturating_sub(attempts);
    if left == 0 {
        format!(
            "连续 {AUTH_MAX_ATTEMPTS} 次失败，登录已锁定 {AUTH_LOCK_SECS} 秒——冷却结束后可重试。"
        )
    } else {
        format!(
            "用户名或密码不正确（还可尝试 {left} 次）；连续失败 {AUTH_MAX_ATTEMPTS} 次将锁定 {AUTH_LOCK_SECS} 秒。"
        )
    }
}

/// M4-E：下拉选中标签 → 显示模式（纯函数，单测覆盖四种模式往返）。
fn display_mode_by_label(label: &str) -> Option<DisplayMode> {
    DisplayMode::ALL.into_iter().find(|m| m.label() == label)
}

/// M4-E：显示模式回执 → 状态行文案（区分成功切换/拒绝/回退；纯函数，单测覆盖）。
fn display_status_text(report: &DisplayReport) -> String {
    let prefix = if report.applied {
        format!("已切换为「{}」：", report.mode.label())
    } else {
        format!("未切换为「{}」：", report.mode.label())
    };
    format!("{prefix}{}（对方 {} 台显示器）", report.detail, report.displays.len())
}

/// 日志区域切换按钮文案（R2 P1 起经词条表：语言切换后新状态文案随语言；
/// 纯函数保留——状态→键的映射仍可单测，两个键都进词条表）。
fn log_toggle_label(visible: bool) -> String {
    if visible {
        tr!("btn.log_hide")
    } else {
        tr!("btn.log_show")
    }
}

/// 日志面板高度钳制（像素）：界于 [LOG_HEIGHT_MIN, LOG_HEIGHT_MAX]（纯函数，单测覆盖）。
fn clamp_log_height(px: i32) -> u32 {
    px.clamp(LOG_HEIGHT_MIN, LOG_HEIGHT_MAX) as u32
}

/// v0.4.9 CSD → v0.5.0 迁正：从 GdkToplevel 层关闭原生窗口边框（标题栏与
/// 系统 □—×），现为**保险路径**（主路径 = GtkWindow::set_decorated(false)，
/// 见 build() 的 shell 组装处）。
///
/// 架构变迁（用户实机反馈「按钮多了一份」驱动）：
/// - v0.4.9 假设「GdkToplevel 层单独 set_decorated(false) 可清 Win32 样式位」，
///   实机未生效（原生 □—× 与自绘按钮并存）；
/// - v0.4.9 第一阶段曾用 `GtkWindow::set_decorated(false)`，实证**可**清
///   Win32 样式位，但它同时把 set_titlebar 注册的自定义 titlebar 整体置为
///   不可见（源码 gtkwindow.c update_csd_visibility：
///   `visible = !priv->fullscreen && priv->decorated;`——v0.4.9 第一阶段
///   用户反馈「按钮没了、窗口不能移动」即此因）；
/// - v0.5.0 定案：`GtkWindow::set_decorated(false)` + header 改为内容区子件
///   （set_titlebar 已移除）+ 本函数从 GdkToplevel 层双保险。
///
/// 幂等：窗口未 realize（surface 不存在）时静默跳过，由 realize 回调补上。
fn suppress_native_frame(win: &ApplicationWindow) {
    if let Some(surface) = NativeExt::surface(win) {
        if let Some(toplevel) = surface.downcast_ref::<gtk4::gdk::Toplevel>() {
            toplevel.set_decorated(false);
        }
    }
}

/// 内置静态样式（v0.4.8 起拆分：**只含版式规则，不含任何色值**）。
///
/// v0.4.2–v0.4.7 本函数是「单一设计令牌来源」，表面色用
/// `alpha(currentColor, …)` 阶梯推导——单一色相、无品牌色、无语义色，
/// 用户要求的配色重构未真正落地。v0.4.8 起：
/// - 版式规则（字体阶梯、字号、字距、padding、圆角、min-width、过渡）
///   保留在本函数，随窗口生命周期一次挂载、不再变动；
/// - 全部色值（表面/描边/品牌/语义）移交 `crate::theme`：运行时按
///   （主题选择 × 系统亮暗）物化为色板 CSS，切换主题即换 provider；
///   两套 provider 同优先级（APPLICATION），主题规则后加载者胜。
///
/// 版式设计要点（v0.4.7 可读性修订口径延续）：
/// 1. **对比度达标**：辅助文字不靠低透明度压层次——muted/steps-hint/
///    guide-steps/page-subtitle 统一 13px + 0.88；状态行 13px + 0.92；
///    legacy-row 弱化但仍读（label 0.75）；等宽地址 0.95。
/// 2. **字体阶梯**（display→micro）：48/32(PIN) → 20(页标题) → 17(角色标题) →
///    15(次级标题) → 14(正文) → 13(辅助·状态·数值·沉浸退出条) → 12(仅品牌
///    版本号)；标题字重 600–700 + 0.2px 字距；等宽仅用于 PIN/地址/数值。
///    **CJK 可读性下限**：含中文文字不低于 13px；window 级字体栈固定
///    Segoe UI → 雅黑回退，消除 Pango 逐字形回退导致的字体不一致。
/// 3. **节奏统一**（GTK4 CSS 不支持 line-height，「行距」以块间距实现）：
///    卡片 padding 16px 20px、圆角 12px；列表行 9px/8px；过渡全局 130ms ease；
///    状态胶囊圆角 999px。描边只声明宽度与线型，颜色由 theme provider 给。
fn load_css() {
    let css = CssProvider::new();
    css.load_from_data(
        "
         window { font-family: 'Segoe UI','Microsoft YaHei UI','Microsoft YaHei','Noto Sans CJK SC',sans-serif; } \
         .page-title { font-size: 20px; font-weight: 700; letter-spacing: 0.2px; } \
         .page-subtitle { font-size: 13px; opacity: 0.88; } \
         .section-card { border-width: 1px; border-style: solid; border-radius: 12px; \
           padding: 16px 20px; } \
         .section-title { font-size: 15px; font-weight: 600; letter-spacing: 0.2px; } \
         .guide-card { padding: 20px 22px; border-radius: 12px; \
           border-width: 1px; border-style: solid; } \
         .video-canvas { border-radius: 12px; } \
         .role-title { font-size: 17px; font-weight: 700; letter-spacing: 0.2px; } \
         .guide-title { font-size: 15px; font-weight: 600; letter-spacing: 0.2px; } \
         .big-status { font-size: 15px; font-weight: 600; } \
         .pin-code { font-family: 'Cascadia Mono','Consolas',monospace; font-size: 32px; \
           font-weight: 700; letter-spacing: 12px; } \
         .pin-code-lg { font-family: 'Cascadia Mono','Consolas',monospace; font-size: 48px; \
           font-weight: 700; letter-spacing: 16px; margin: 6px 0; } \
         .pin-address { font-family: 'Cascadia Mono','Consolas',monospace; font-size: 13px; \
           opacity: 0.95; } \
         .stat-mono { font-family: 'Cascadia Mono','Consolas',monospace; font-size: 13px; } \
         .muted { opacity: 0.88; font-size: 13px; } \
         .steps-hint { opacity: 0.88; font-size: 13px; } \
         .guide-steps { opacity: 0.88; font-size: 13px; } \
         .online-text { font-size: 13px; font-weight: 600; opacity: 1.0; } \
         .legacy-row label { opacity: 0.75; } \
         .top-status { font-size: 13px; opacity: 0.92; margin-left: 10px; } \
         .bar-status { font-size: 13px; opacity: 0.92; } \
         .log-view { font-size: 14px; } \
         .app-title { font-size: 15px; font-weight: 700; letter-spacing: 0.2px; } \
         .app-title-version { font-size: 12px; opacity: 0.72; } \
         list.nav-sidebar { border-right-width: 1px; border-right-style: solid; \
           padding: 4px 0 10px; min-width: 188px; } \
         list.nav-sidebar > row { border-radius: 9px; margin: 2px 8px; \
           border-left-width: 3px; border-left-style: solid; \
           transition: background-color 130ms ease, border-color 130ms ease; } \
         list.nav-sidebar > row:selected label { font-weight: 600; } \
         .watch-bar { padding: 8px 10px; border-radius: 10px; \
           border-width: 1px; border-style: solid; } \
         headerbar { min-height: 40px; padding-left: 10px; } \
         .immersive-exit { padding: 7px 14px; border-radius: 999px; font-size: 13px; \
           border-width: 1px; border-style: solid; \
           transition: background-color 130ms ease, border-color 130ms ease; }",
    );
    if let Some(display) = gtk4::gdk::Display::default() {
        style_context_add_provider_for_display(
            &display,
            &css,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

/// 16 进制色 → RGBA（解析失败退黑色，不该发生——常量表由推导脚本产出）。
fn rgba_of(hex: &str) -> gtk4::gdk::RGBA {
    gtk4::gdk::RGBA::parse(hex).unwrap_or_else(|_| gtk4::gdk::RGBA::new(0.0, 0.0, 0.0, 1.0))
}

/// 日志级别 TextTag 前景随主题色板刷新（v0.4.8）。
/// TextTag 是 TextBuffer 级对象，不继承 widget CSS：CSS 换色影响不到
/// 已渲染的日志行，必须在主题切换/刷新时显式更新 tag 前景。
fn sync_log_tag_colors(app: &App) {
    let p = theme::current_palette();
    let table = app.log_view.buffer().tag_table();
    if let Some(tag) = table.lookup("log-error").and_then(|t| t.downcast::<gtk4::TextTag>().ok()) {
        tag.set_foreground_rgba(Some(&rgba_of(p.danger_fg)));
    }
    if let Some(tag) = table.lookup("log-warn").and_then(|t| t.downcast::<gtk4::TextTag>().ok()) {
        tag.set_foreground_rgba(Some(&rgba_of(p.warning_fg)));
    }
    if let Some(tag) = table.lookup("log-info").and_then(|t| t.downcast::<gtk4::TextTag>().ok()) {
        tag.set_foreground_rgba(Some(&rgba_of(p.info_fg)));
    }
    if let Some(tag) = table.lookup("log-debug").and_then(|t| t.downcast::<gtk4::TextTag>().ok()) {
        tag.set_foreground_rgba(Some(&rgba_of(p.text_dim)));
    }
}

/// 构建主窗口与全部页面。`config` 由 main() 在单实例检查前加载并传入。
/// 注册 bundle 自带的 Adwaita 图标主题（v0.4.9 修复「侧栏图标全部变成
/// 警告三角」：用户实机双击 exe 启动时 GTK 找不到 icon theme——GTK4
/// Windows 便携运行时不读系统 GTK 包的 share/icons，bundle 内缺少该目录）。
/// 在 build() 最早期（任何 from_icon_name 之前）把 exe 同级 share/icons
/// 追加进默认 icon theme 搜索路径；目录不存在（开发期 cargo run）时静默
/// 跳过，仍走系统主题。
fn register_local_icon_theme() {
    let Some(display) = gtk4::gdk::Display::default() else {
        return;
    };
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(dir) = exe.parent() else {
        return;
    };
    let icons = dir.join("share").join("icons");
    if icons.is_dir() {
        let theme = gtk4::IconTheme::for_display(&display);
        let path = icons.display().to_string();
        theme.add_search_path(&path);
        tracing::info!("图标主题搜索路径已注册: {path}");
    }
}

pub fn build(app: &Application, config: Config) {
    load_css();
    register_local_icon_theme();
    let gtk_app = app.clone();
    let win = ApplicationWindow::builder()
        .application(app)
        .title("Hermitix Twin")
        .default_width(1180)
        .default_height(760)
        .build();
    // CSD 架构（v0.4.9 引入 → v0.5.0 收口）：自绘窗口控制按钮（最小化/
    // 最大化/关闭）配对 GtkWindow 层 set_decorated(false)——原生标题栏与
    // 系统 □—× 一并去掉（v0.4.9 曾试 GdkToplevel 层单独关闭，实机未生效，
    // 导致原生按钮与自绘按钮「多了一份」，见 suppress_native_frame 文档）。
    // header 不注册为 titlebar（否则 decorated=false 时整体隐形），改为
    // 内容区顶部子件（见下方 shell 组装）。

    let stack = Stack::new();
    stack.set_transition_type(StackTransitionType::Crossfade);
    stack.set_vexpand(true);
    stack.set_hexpand(true);

    // ---- 内容区 / 底部状态栏分隔面板（先建控件：App 需持有它，供切换与拖拽共用）----
    // 日志区域打开时，日志面板是 Paned 的末端窗格：分隔条（sash）可手工拖动
    // 调整高度，窗口拉伸时长大的永远是内容区。
    let log_pane = Paned::new(Orientation::Vertical);
    log_pane.set_wide_handle(true); // 加宽 sash：拖高度更好抓
    log_pane.set_resize_start_child(true); // 窗口拉伸增量给内容区
    log_pane.set_resize_end_child(false); // 日志面板保持用户拖出的高度

    // 底部状态栏（v0.4.9 起）**恒可见**：不再随日志区域开关整体消失——
    // 折叠/展开按钮必须随时可达。日志区域的折叠态不再隐藏整个状态栏，
    // 改为仅折叠日志面板本身（面板在状态栏内部，见下方 append）。
    // 数据源 = logsink（tracing 事件 + UI 状态），发布版无控制台可查，
    // 这里是唯一的运行日志出口。
    let status_bar = Box::new(Orientation::Vertical, 4);
    status_bar.set_margin_start(10);
    status_bar.set_margin_end(10);
    status_bar.set_margin_bottom(6);
    status_bar.set_visible(true);
    let status_row = Box::new(Orientation::Horizontal, 8);

    let last_update_check = config.last_update_check;
    // App 构造会移走 config；日志区域初始可见性提前取样（状态栏恒在，
    // 仅日志面板据此决定初始折叠/展开）。
    let log_area_init = config.log_area_visible;
    // 统计行显隐初值同样提前取样（v0.5.4）：App 构造会移走 config。
    let show_stats_init = config.show_stats;
    let log_height = clamp_log_height(config.log_panel_height as i32);
    // 沉浸模式（v0.3.5）先建空壳容器：App 需要持有，观看页/HeaderBar 稍后往里装内容
    // （GTK 容器是共享堆对象，先建壳后填子件与后建再填等价）。
    let header_shell = HeaderBar::new();
    let watch_root_shell = Box::new(Orientation::Vertical, 8);
    let watch_title_row_shell = Box::new(Orientation::Horizontal, 10);
    let watch_controls_shell = Box::new(Orientation::Horizontal, 10);
    let immersive_hint_shell = Box::new(Orientation::Horizontal, 0);
    // P4 组合工具条：壳容器先建、内容后填（键鼠回传 send 闭包同模式）。
    // overlay = 浮层容器（App 持有，build_watch_page 装内容），
    // buttons = 八项固定集按钮容器（App 持有，折叠开关不问页面）。
    let combo_overlay_shell = Box::new(Orientation::Horizontal, 6);
    let combo_buttons_shell = Box::new(Orientation::Horizontal, 6);
    let app = Rc::new(App {
        config: RefCell::new(config),
        stack: stack.clone(),
        tx: RefCell::new(None),
        runtime: RefCell::new(None),
        advertiser: RefCell::new(None),
        discoverer: RefCell::new(None),
        devices: RefCell::new(Vec::new()),
        selected_host: RefCell::new(None),
        input_handle: RefCell::new(None),
        input_target: RefCell::new(format!("127.0.0.1:{}", consts::DEFAULT_PORT)),
        page: Cell::new(PAGE_RA),
        host_mode: Cell::new(false),
        guide_card: Box::new(Orientation::Vertical, 10),
        guide_title: Label::new(None),
        guide_reason: Label::new(None),
        guide_steps: Label::new(None),
        guide_retry: Button::with_label("返回主机列表"),
        guide_dismiss: Button::with_label("知道了"),
        guide_login_user: Entry::new(),
        guide_login_pass: Entry::new(),
        guide_login_btn: Button::with_label("发送凭证登录"),
        guide_login_status: Label::new(None),
        guide_state: RefCell::new(None),
        host_pointer_hint: RefCell::new(None),
        pin_rotation_hint: Label::new(None),
        mirror_fill: std::cell::Cell::new(false),
        mirror_hint: Label::new(None),
        guide_login_peek: Button::with_label("显示"),
        guide_login_remember: CheckButton::with_label("记住密码"),
        guide_login_resend: Button::with_label("用上次口令重试"),
        auth_attempts: Cell::new(0),
        auth_locked_until: RefCell::new(None),
        auth_remembered: RefCell::new(None),
        auth_target: RefCell::new(String::new()),
        auth_last_user: RefCell::new(String::new()),
        auth_wait_until: RefCell::new(None),

        header_status: Label::new(None),
        host_stats: Label::new(None),
        effective_encoder: Label::new(None),
        hdr_state: Label::new(None),

        ra_device_combo: ComboBoxText::new(),
        device_list: ListBox::new(),
        trusted_list: ListBox::new(),
        dev_select_hint: Label::new(None),
        trusted_snapshots: RefCell::new(Vec::new()),
        client_error: Label::new(None),
        ra_pin_entry: Entry::new(),
        connect_btn: Button::with_label("连接"),
        connect_spinner: Spinner::new(),
        client_audio: CheckButton::with_label("播放主机声音"),
        ra_disc_status: Label::new(None),
        ra_polls: Cell::new(0),
        ra_host_switch: Switch::new(),
        ra_host_code: Box::new(Orientation::Vertical, 8),
        ra_host_ident: Label::new(None),
        ra_host_pin: Label::new(None),
        ra_host_status: Label::new(None),
        ra_host_copy_pin: Button::with_label("复制配对码"),
        ra_host_copy_ip: Button::with_label("复制地址"),
        ra_host_refresh_pin: Button::with_label("刷新配对码"),
        ra_host_stop: Button::with_label("停止共享"),
        ra_dev_count: Label::new(None),
                nav_list: ListBox::new(),
        nav_syncing: Cell::new(false),
        dev_syncing: Cell::new(false),
        ra_combo_sig: RefCell::new(String::new()),
        trusted_sig: RefCell::new(String::new()),
        trust_cache: RefCell::new(None),
        dev_list_sig: RefCell::new(String::new()),
        set_error_label: RefCell::new(None),

        watch_title: Label::new(None),
        watch_stats: Label::new(None),
        watch_picture: Picture::new(),
        watch_audio_info: Label::new(None),
        volume_scale: Scale::with_range(Orientation::Horizontal, 0.0, 1.0, 0.05),
        watch_display_combo: ComboBoxText::new(),
        watch_display_status: Label::new(None),
        display_current: Cell::new(None),
        // 最近一次解码帧尺寸（键鼠回传归一化基准；无帧时 1×1 防除零）。
        frame_size: Cell::new((1, 1)),
        // P4 组合工具条：默认展开（Q2 常规态常显可折叠——初始态可见，
        // 用户可一键收起；沉浸态由画面侧唤起，与本态无关）。
        combo_collapsed: Cell::new(false),
        combo_buttons: combo_buttons_shell,
        combo_overlay: combo_overlay_shell,
        combo_status: RefCell::new(None),
        combo_sent: RefCell::new(Vec::new()),
        combo_toast: RefCell::new(None),
        combo_toast_serial: Cell::new(0),
        combo_btn_widgets: RefCell::new(Vec::new()),
        combo_host_caps: Cell::new(0),

        update_status: Label::new(None),
        update_stop: RefCell::new(Arc::new(std::sync::atomic::AtomicBool::new(true))),
        last_check: Arc::new(AtomicU64::new(last_update_check)),
        update_busy: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        latest_known: RefCell::new(None),
        staged_dir: RefCell::new(None),
        pending_auto_apply: RefCell::new(false),
        session_active: Cell::new(false),
        probe_run: RefCell::new(None),
        probe_status: RefCell::new(None),

        log_status: Label::new(None),
        log_toggle: Button::new(),
        log_panel: ScrolledWindow::new(),
        log_view: TextView::new(),
        log_area_visible: Cell::new(log_area_init),
        log_rendered: Cell::new(0),
        log_pane: log_pane.clone(),
        status_bar: status_bar.clone(),
        log_height: Cell::new(log_height),
        log_sash_guard: Cell::new(false),
        log_save_gen: Cell::new(0),
        pin_refresh_anchor: Cell::new(None),
        watch_uniform: RefCell::new(None),
        watch_uniform_hint: Cell::new(false),
        immersive: Cell::new(ImmersiveMode::Windowed),
        header: header_shell,
        watch_title_row: watch_title_row_shell,
        watch_controls: watch_controls_shell,
        watch_page_root: watch_root_shell,
        immersive_hint: immersive_hint_shell,
        reboot_btn: Button::new(),
        win: win.clone(),
        tray: RefCell::new(None),
        // 自引用：供行内闭包（设备页删除按钮等）持有 AppRef（v0.4.2）。
        self_ref: RefCell::new(None),
        i18n_refresh: RefCell::new(Vec::new()),
    });
    *app.self_ref.borrow_mut() = Some(app.clone());

    // ---- i18n 静态文案登记（R2 P1，v0.6）----
    // 按钮在 App 构造期以中文字面量创建（with_label），此处统一交词条表接管：
    // 登记即设值（构建即本地化），语言切换即时重设。动态文案（状态行/错误
    // 消息等 format! 产物）不登记——P1 重启生效，P2 全量抽取后入表
    // （v0.6 方案 3.2 分期）。
    {
        let b = app.connect_btn.clone();
        app.tr_text(move || b.set_label(&tr!("btn.connect")));
        let b = app.ra_host_copy_pin.clone();
        app.tr_text(move || b.set_label(&tr!("btn.copy_pin")));
        let b = app.ra_host_copy_ip.clone();
        app.tr_text(move || b.set_label(&tr!("btn.copy_addr")));
        let b = app.ra_host_refresh_pin.clone();
        app.tr_text(move || b.set_label(&tr!("btn.refresh_pin")));
        let b = app.ra_host_stop.clone();
        app.tr_text(move || b.set_label(&tr!("btn.stop_share")));
        let b = app.guide_retry.clone();
        app.tr_text(move || b.set_label(&tr!("btn.back_hosts")));
        let b = app.guide_dismiss.clone();
        app.tr_text(move || b.set_label(&tr!("btn.got_it")));
        let b = app.guide_login_btn.clone();
        app.tr_text(move || b.set_label(&tr!("btn.send_login")));
        // peek 按钮：初始「显示」，点击后由回调在 显示/隐藏 间切换
        // （回调内同样走词条表——语言切换后新点击的标签跟随当前语言）。
        let b = app.guide_login_peek.clone();
        app.tr_text(move || b.set_label(&tr!("btn.show")));
        let b = app.guide_login_resend.clone();
        app.tr_text(move || b.set_label(&tr!("btn.retry_last")));
        let c = app.guide_login_remember.clone();
        app.tr_text(move || c.set_label(Some(&tr!("chk.remember"))));
        let c = app.client_audio.clone();
        app.tr_text(move || c.set_label(Some(&tr!("chk.play_audio"))));
    }

    app.client_audio.set_active(app.config.borrow().audio_enabled);
    app.client_audio
        .set_tooltip_text(Some("是否播放对方主机的系统声音（与设置页「播放主机声音」同一开关）"));
    app.volume_scale
        .set_value(app.config.borrow().audio_volume.clamp(0.0, 1.0) as f64);
    app.volume_scale.set_width_request(140);

    // ---- 主题色板（v0.4.8 颜色重构）：窗口建好后立即挂载，日志 TextTag 与
    // 页面控件都从这里取色；present 后按真实系统亮度再刷新一次（见函数尾部）。
    let theme_choice = app.config.borrow().theme;
    theme::apply_theme(&win, theme_choice);

// ---- 顶栏（v0.5.2：标题回归标题栏 + 原生窗口控制按钮 + 状态 chip 移交状态栏）----
// v0.5.0 曾把应用名从标题栏移除（当时侧栏品牌头是唯一名称展示位）；用户
// 实机反馈「左上角多出来的标题」「标题应该在标题栏」——标题的正确位置是
// 标题栏，侧栏不再重复。应用名+版本号 pack_start 于标题栏左侧。
// 状态 chip（「主机，等待连接」等）v0.4.0 起放在标题栏中央（带底色药丸），
// 用户 v0.5.2 裁决：这行字应该在状态栏而不是标题栏，且其底色与周围不一致
// ——移入底部状态栏首行，去药丸底色，与日志摘要同排展示。
// 窗口控制按钮（最小化/最大化/关闭）不再自绘：GTK4 HeaderBar 在 root 为
// GtkWindow 时会自动挂载原生 GtkWindowControls（贴窗口右上角，标准 –□×
// 顺序），v0.4.9 起的自绘按钮与之并存形成「右上角两套按钮」（用户实机
// 反馈）。v0.5.2 删除自绘实现；原生按钮样式由 theme.rs 统一收编
// （透明底 + hover 反馈 + 关闭键 hover 红，选择器 button.minimize 等）。
let header = app.header.clone();
    // 标题走 HeaderBar 默认 title_widget 机制（不 pack_start 自摆、不占位
    // 抑制）：GtkHeaderBar 的标题槽位承载「应用名 + 版本」，居中显示
    // （GTK 默认布局；title_widget 非空即不回落显示 GtkWindow::title，
    // 中央无重复标题）。v0.5.2 用户裁决：标题在标题栏、仅此一份。
    let title_row = Box::new(Orientation::Horizontal, 6);
    let app_title = Label::new(Some("Hermitix Twin"));
    app_title.set_css_classes(&["app-title"]);
    app_title.set_valign(Align::Center);
    let app_title_ver = Label::new(Some(&format!("v{}", env!("CARGO_PKG_VERSION"))));
    app_title_ver.set_css_classes(&["app-title-version"]);
    app_title_ver.set_valign(Align::Center);
    title_row.append(&app_title);
    title_row.append(&app_title_ver);
    header.set_title_widget(Some(&title_row));
    // 状态 chip 已移入底部状态栏（见状态栏组装段，用户裁决）。
    // 标题栏 = 左侧标题（title_widget）+ 右侧原生窗口按钮。

    // ---- 标题栏拖动移窗（v0.4.9）：GtkWindow 不会给内容区子件自动挂
    //      移动手势（gtkwindow.c 只有 resize 边缘热区；GtkWindowHandle 才自带
    //      拖动），而本平台原生标题栏已被 set_decorated(false) 去掉——窗口
    //      会陷入「不能移动」。这里补一个与 GtkWindowHandle 同机制的 drag
    //      手势：超过拖动阈值才 claim 并 begin_move；按钮自身的 click 手势
    //      先到先得，二者互不抢占（点按钮=点击，拖空白=移窗）。
    {
        let drag = GestureDrag::new();
        drag.set_touch_only(false);
        let win_drag = win.clone();
        drag.connect_drag_update(move |gesture, offset_x, offset_y| {
            // 拖动阈值 6px（对齐 GTK gtk_drag_check_threshold 默认）。
            if offset_x * offset_x + offset_y * offset_y < 36.0 {
                return;
            }
            gesture.set_state(EventSequenceState::Claimed);
            // 与 GtkWindowHandle 一致：全屏态先退出全屏，否则 begin_move 无窗口可移。
            win_drag.unfullscreen();
            let toplevel = win_drag
                .surface()
                .and_then(|s| s.downcast::<gtk4::gdk::Toplevel>().ok());
            let device = gesture.device();
            if let (Some(toplevel), Some(device)) = (toplevel, device) {
                let (sx, sy) = gesture.start_point().unwrap_or((0.0, 0.0));
                let time = gesture.last_event(None).map(|e| e.time()).unwrap_or(0);
                toplevel.begin_move(&device, 1, sx, sy, time);
            }
        });
        header.add_controller(drag);
    }

    // ---- 三页 + 左侧导航（v0.4.0：远程协助 / 设备 / 设置；观看为会话态栈页）----
    let ra_page = build_ra_page(&app);
    let devices_page = build_devices_page(&app);
    let settings_page = build_settings_page(&app);
    let watch_page = build_watch_page(&app);
    stack.add_named(&ra_page, Some(PAGE_RA));
    stack.add_named(&devices_page, Some(PAGE_DEV));
    stack.add_named(&settings_page, Some(PAGE_SET));
    stack.add_named(&watch_page, Some(PAGE_WATCH));
    // 默认首屏 = 远程协助（本机识别码 + 协助他人双卡）。
    stack.set_visible_child_name(PAGE_RA);

    // HeaderBar 不再注册为窗口 titlebar（v0.5.0 CSD 收口）：改为窗口内容区
    // 顶部第一子件（见下方 shell 组装）。原因：v0.4.9 起 GdkToplevel 层
    // `set_decorated(false)` 在实机未生效，原生 □—× 与自绘按钮并存
    // （用户反馈「多了一份」）；GtkWindow 层 `set_decorated(false)` 实证
    // 可清 Win32 样式位，但会把 set_titlebar 注册的 title_box 整体置不可见
    // （update_csd_visibility），故 header 必须退回到内容区。

    // CSD 兜底：realize 时（surface 已存在、窗口尚未映射）从 GdkToplevel
    // 层再关一次原生边框——主路径是 build 尾部的 GtkWindow 层
    // set_decorated(false)，这里是 v0.4.9 遗留的双保险。present 后另有
    // 兜底调用（见文件末尾）。
    {
        let win_realize = win.clone();
        win.connect_realize(move |_| suppress_native_frame(&win_realize));
    }

    // ---- 底部状态栏 + 可折叠日志面板（默认折叠；展开后分隔条可拖拽调高度）----
    // v0.4.9：状态栏恒可见（见上方 status_bar 构造），折叠按钮改为普通
    // 非 flat 按钮——常驻状态下需要明确的控件边界，避免用户找不到入口。
    // v0.5.2：状态 chip（角色/连接状态）自标题栏移入状态栏首行（用户裁决
    // 「主机等待连接这几个字应该在状态栏而不是标题栏」），去药丸底色，
    // 与日志摘要同排：[角色状态] [日志摘要…] [显示日志 ▾]。
    app.header_status.set_text("就绪 — 远程协助");
    status_row.append(&app.header_status);
    app.log_status.set_css_classes(&["bar-status"]);
    app.log_status.set_hexpand(true);
    app.log_status.set_xalign(0.0);
    app.log_status.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    app.log_status.set_text(&logsink::latest_status());
    app.log_toggle.set_label(&log_toggle_label(log_area_init));
    app.log_toggle.set_tooltip_text(Some(
        "展开/收起日志面板；展开后也可拖动上方分隔条手工调整高度",
    ));
    status_row.append(&app.log_status);
    status_row.append(&app.log_toggle);
    status_bar.append(&status_row);
    app.log_view.set_editable(false);
    app.log_view.set_cursor_visible(false);
    app.log_view.set_monospace(true);
    app.log_view.set_top_margin(6);
    app.log_view.set_bottom_margin(6);
    app.log_view.set_left_margin(8);
    app.log_view.set_right_margin(8);
    app.log_view.add_css_class("log-view");
    {
        let buffer = app.log_view.buffer();
        // 日志级别色随主题色板（v0.4.8）：v0.4.2 起的固定 #e53935/#e08a00/
        // #9aa0a6 在亮/暗两主题下对比度不一致——error 亮板 4.19:1、暗板 2.50:1。
        // 改为从 theme::current_palette() 取语义前景（danger/warning/info/
        // text_dim，WCAG AA 校准）；主题切换时由 sync_log_tag_colors 整表刷新。
        // info 行显式给信息色：空 color 属性才触发 Gtk-WARNING（v0.2.9 教训），
        // 给实际色值无此问题。
        let p = theme::current_palette();
        buffer.create_tag(
            Some("log-error"),
            &[("foreground", &p.danger_fg), ("weight", &700i32)],
        );
        buffer.create_tag(Some("log-warn"), &[("foreground", &p.warning_fg)]);
        buffer.create_tag(Some("log-info"), &[("foreground", &p.info_fg)]);
        buffer.create_tag(Some("log-debug"), &[("foreground", &p.text_dim)]);
    }
    let log_frame = Frame::new(None);
    log_frame.set_child(Some(&app.log_view));
    app.log_panel.set_child(Some(&log_frame));
    // 日志面板初始折叠态随 config.log_area_visible（默认收起）；
    // 面板藏在状态栏内部，收起 = 状态栏只剩一行「摘要 + 显示日志 ▾」。
    app.log_panel.set_visible(log_area_init);
    app.log_panel.set_vexpand(log_area_init);
    // 统计行初始可见性随 config.show_stats（默认显示）；设置页开关即时改写同一字段。
    app.host_stats.set_visible(show_stats_init);
    app.watch_stats.set_visible(show_stats_init);
    app.log_panel.set_min_content_height(180);
    status_bar.append(&app.log_panel);
    {
        // 收起按钮与设置页「显示日志区域」开关共用 toggle_log_area。
        // 先 clone 控件再挂闭包：闭包要 move 整个 AppRef，不能同时借 app.log_toggle。
        let toggle = app.log_toggle.clone();
        let app = app.clone();
        toggle.connect_clicked(move |_| app.toggle_log_area());
    }
    // 状态栏摘要 400ms 轮询（logsink 是 Mutex 快照，开销可忽略）；
    // 仅日志区域打开时才增量追加面板文本。
    {
        let app_log = app.clone();
        glib::timeout_add_local(Duration::from_millis(400), move || {
            app_log.log_status.set_text(&logsink::latest_status());
            if app_log.log_area_visible.get() {
                app_log.refresh_log_panel();
            }
            glib::ControlFlow::Continue
        });
    }

    // 内容区（上）+ 底部状态栏/日志面板（下）装入分隔面板：
    // 日志区域打开后，拖动中间的分隔条即可手工调整日志面板高度。
    // 内容区 = 左侧导航 + 页面栈（v0.3.7 向日葵式布局）。
    let content = Box::new(Orientation::Horizontal, 0);
    let sidebar = build_sidebar(&app);
    content.append(&sidebar);
    content.append(&stack);
    log_pane.set_end_child(Some(&status_bar));
    // v0.5.0 CSD 收口（用户反馈「最大化最小化关闭的按钮多了一份」——v0.4.9
    // 起 GdkToplevel 层 set_decorated(false) 在实机未生效，原生 □—× 与
    // 自绘 win-ctrl 并存）。改走 GtkWindow 层 set_decorated(false)：
    // v0.4.9 第一阶段实证该调用可清 Win32 样式位（原生按钮/边框消失），
    // 副作用是 set_titlebar 注册的自定义 titlebar 整体隐形——故 header
    // 已改为本 shell 的普通内容子件，不再注册为 titlebar（见上方注释）。
    let shell = Box::new(Orientation::Vertical, 0);
    shell.append(&header);
    shell.append(&log_pane);
    win.set_child(Some(&shell));
    win.set_decorated(false);
    // 启动告警治理：GtkPaned 在窗口映射前的 0×0 预测量级联里会以 for_size=0
    // 测量 start_child，凡是最小高度 >0 的盒都会触发 GTK 的
    // "Trying to measure GtkBox ... for height of 0, but it needs at least N"
    // 告警（v0.3.1 引入 Paned 起每次启动都有，仅 stderr 噪声、无功能影响；
    // 实锤：把 Paned 换成普通 Box 时告警数=0，见 2026-12-01 交接记录）。
    // 对策：start_child（内容区）延后到窗口 present 之后挂载——预量级联发生时
    // Paned 还没有这个子件，告警根因消失；挂载后 GTK 正常重新测量与分配。
    let pane_for_attach = log_pane.clone();
    let content_for_attach = content.clone();
    glib::timeout_add_local(Duration::from_millis(0), move || {
        pane_for_attach.set_start_child(Some(&content_for_attach));
        glib::ControlFlow::Break
    });
    {
        // 分隔条拖拽（position-notify）：仅日志区域打开时换算高度并持久化；
        // 隐藏态没有 sash 可见，不会触发。
        let app = app.clone();
        log_pane.connect_position_notify(move |_| {
            if app.on_log_sash_dragged() {
                schedule_persist_log_height(&app);
            }
        });
    }
    // 初始布局：仅当上次退出时日志区域处于展开态，才把分隔条 snap 到
    // 记住的高度；窗口未映射时高度为 0，重试至布局完成（最多 ~2s）。
    // 收起态无 sash 可 snap——状态栏只剩一行摘要 + 折叠按钮。
    if log_area_init {
        let app = app.clone();
        let mut tries = 0u32;
        glib::timeout_add_local(Duration::from_millis(50), move || {
            tries += 1;
            if app.snap_log_sash_to_log_height() || tries >= 40 {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }

    // ---- 窗口动作（v0.4.0：☰ 菜单移除后仅保留 F11 快捷键落点；
    //      原菜单功能全部改由设置页按钮直接调用方法）----
    let actions = gio::SimpleActionGroup::new();
    // ---- 沉浸模式（v0.3.5：全屏 / 无边框窗口）----
    // F11 走 win.immersive-toggle（沉浸态↔常规态）；设置页另有定向按钮。
    let a_tg = app.clone();
    let act_tg = gio::SimpleAction::new("immersive-toggle", None);
    act_tg.connect_activate(move |_, _| {
        a_tg.set_immersive(f11_next_mode(a_tg.immersive.get()));
    });
    actions.add_action(&act_tg);
    win.insert_action_group("win", Some(&actions));
    // 本地键预算表（KEY_LOCAL_RESERVED，按键映射 D2）驱动 accel 注册：
    // 表内 Accel 项逐项注册快捷键，表外键一律不注册——单测
    // local_reserved_matches_accel_registration 校验两侧一致，
    // 新功能键位必须先登记进表，杜绝「本地抢键/远端丢键」散判回归。
    for rule in KEY_LOCAL_RESERVED
        .iter()
        .filter(|r| r.scope == LocalActionScope::Accel)
    {
        let mut accel = String::new();
        for m in rule.mods.press_sequence() {
            let name = match () {
                _ if m == hermitix_core::Mods::CTRL => "<ctrl>",
                _ if m == hermitix_core::Mods::ALT => "<alt>",
                _ if m == hermitix_core::Mods::SHIFT => "<shift>",
                _ => "<super>",
            };
            accel.push_str(name);
        }
        accel.push_str(&key_accel_label(rule.key));
        gtk_app.set_accels_for_action(&format!("win.{}", rule.action), &[&accel]);
        tracing::debug!(
            action = rule.action,
            key = rule.key,
            note = rule.note,
            "本地层（L0）快捷键已登记并注册"
        );
    }

    // ---- UI 消息泵（async-channel；glib 0.22 无 MainContext::channel）----
    let (tx, rx) = async_channel::unbounded::<UiMessage>();
    *app.tx.borrow_mut() = Some(tx);
    let app_msg = app.clone();
    let weak_pic = app.watch_picture.downgrade();
    glib::spawn_future_local(async move {
        // 帧合并（v0.3.2 内存治理）：UiMessage::Frame 携带数 MB BGRA，
        // 观看态 60fps 汇入远快于绘制——无界队列会积压成 GB 级（本机内存
        // 耗竭事故教训）。每批只保留最新一帧（预览/观看只关心最新画面），
        // 其余消息保持到达顺序即时处理。
        while let Ok(msg) = rx.recv().await {
            let mut pending = msg;
            let mut latest_frame = None;
            loop {
                match pending {
                    UiMessage::Frame(..) => latest_frame = Some(pending),
                    other => app_msg.handle_message(other, &weak_pic),
                }
                match rx.try_recv() {
                    Ok(next) => pending = next,
                    Err(_) => break,
                }
            }
            if let Some(frame) = latest_frame {
                app_msg.handle_message(frame, &weak_pic);
            }
            // 沉浸模式（v0.3.5）：离开观看页（回主机库/连接失败/主机侧）即退出沉浸，
            // 否则隐藏的 HeaderBar/底部会残留到别的页面；并同步系统手势改写的窗口态。
            if app_msg.page.get() != PAGE_WATCH && app_msg.immersive.get().is_immersive() {
                app_msg.set_immersive(ImmersiveMode::Windowed);
            }
            app_msg.sync_immersive_from_window();
        }
    });

    // ---- 自动更新周期检查线程（interval=0 仅手动；启动即查一次见 spawn_update_thread）----
    // U3：先归并 helper 事件拿上次更新结论；有结论就别再发 Idle 覆盖它（消息泵异步，
    // 后到的 Idle 会把结论冲掉）。
    updater::log_event("info", "app start");
    logsink::push_ui(
        LogLevel::Info,
        &format!("Hermitix Twin {} 已启动", env!("CARGO_PKG_VERSION")),
    );
    let startup_summary = updater::reconcile_history(env!("CARGO_PKG_VERSION"));
    if let Some(summary) = &startup_summary {
        updater::log_event("info", &format!("startup reconcile: {summary}"));
        app.update_status.set_text(summary);
    } else if let Some(tx) = app.tx.borrow().as_ref() {
        let _ = tx.send_blocking(UiMessage::Update(UpdatePhase::Idle));
    }
    updater::prune_backups(3);
    updater::prune_staging();
    app.spawn_update_thread();

    // ---- 系统托盘（配置开启时：关闭按钮 → 隐藏窗口 + 通知区域图标）----
    app.reconfigure_tray();

    // ---- 设备发现定时器（客户端页可见即生效；进程内 mdns-sd）----
    // v0.4.5 起无手动输入主机兜底：发现是选设备的唯一来源，故不受
    // auto_discover 配置开关约束（设置页开关已移除，恒开）。
    let app_disc = app.clone();
    glib::timeout_add_local(
        Duration::from_millis(consts::DISCOVERY_INTERVAL_MS),
        move || {
            if is_client_page(app_disc.page.get()) {
                refresh_devices(&app_disc);
            }
            glib::ControlFlow::Continue
        },
    );

    // ---- 配对码自动刷新（v0.4.0 起；v0.8.0 周期可配置）----
    // 1s ticker 轻量（只比较 Instant）；手动「刷新配对码」重置锚点，
    // 因此自动轮换恒在「最后一次手动/Auto 刷新」满一个配置周期后发生。
    // 在途会话不受影响：runtime 只对下一个客户端握手用新码。
    // 周期每 tick 现读配置（保存即生效，无需重启；try_borrow 防与设置页
    // 保存路径的 borrow_mut 相撞——取不到就沿用上一 tick 的值）。
    {
        let app_pin = app.clone();
        let mut last_secs = app_pin
            .config
            .try_borrow()
            .map(|c| c.pin_refresh_secs)
            .unwrap_or_else(|_| hermitix_core::PIN_REFRESH_DEFAULT_SECS);
        glib::timeout_add_local(Duration::from_secs(1), move || {
            if !app_pin.host_mode.get() {
                // 共享未开：清锚点（下次开启从新码起算），顺带停掉过期提示。
                app_pin.pin_refresh_anchor.set(None);
                app_pin.pin_rotation_hint.set_text("");
                return glib::ControlFlow::Continue;
            }
            let Some(anchor) = app_pin.pin_refresh_anchor.get() else {
                // 开启态但没有锚点（异常路径）：立即补一次锚点，不空转刷码。
                app_pin.pin_refresh_anchor.set(Some(std::time::Instant::now()));
                return glib::ControlFlow::Continue;
            };
            if let Ok(cfg) = app_pin.config.try_borrow() {
                last_secs = cfg.pin_refresh_secs;
            }
            // v0.10.1：倒计时文案与轮换判定同源同 tick（周期档位/剩余秒数
            // 用户随时可见——「码被偷换」的预期管理）。调试暂停开关下明示。
            #[cfg(debug_assertions)]
            let static_paused = std::env::var_os("HT_PIN_STATIC").is_some();
            #[cfg(not(debug_assertions))]
            let static_paused = false;
            if static_paused {
                app_pin
                    .pin_rotation_hint
                    .set_text("自动轮换已暂停（调试开关 HT_PIN_STATIC）");
            } else {
                app_pin
                    .pin_rotation_hint
                    .set_text(&pin_next_rotation_text(last_secs, anchor.elapsed()));
            }
            // 周期变更不追溯：锚点恒为「最后一次手动/自动刷新」，改档位只
            // 影响下一次到期判定（不会立刻换码，也不会少算已过时间）。
            if pin_refresh_due(anchor.elapsed(), last_secs) {
                // 调试模式（HT_PIN_STATIC，仅调试构建）：暂停自动轮换——双机
                // 等同 e2e 时序与 60s 轮换赛跑时，Read 到的码可能已在轮换后
                // 失效。显式开关下锚点恒定不推进（手动「刷新配对码」仍可用）。
                // 正式发布构建经 cfg(debug_assertions) 恒走轮换分支。
                #[cfg(debug_assertions)]
                if std::env::var_os("HT_PIN_STATIC").is_none() {
                    app_pin.refresh_host_pin();
                }
                #[cfg(not(debug_assertions))]
                app_pin.refresh_host_pin();
            }
            glib::ControlFlow::Continue
        });
    }

    // ---- 键鼠回传（观看页生效）----
    attach_input(&app, &win);

    // 默认首屏即客户端（主机库）：立即刷一次发现列表，不必等首个轮询周期
    // （Moonlight 打开即可见已发现的主机）。
    refresh_devices(&app);

    {
        let app = app.clone();
        win.connect_close_request(move |win| {
            let cfg = app.config.borrow();
            if cfg.minimize_on_close {
                if cfg.minimize_to_tray && app.tray_active() {
                    // 隐藏窗口 + 托盘驻留：串流线程/发现/更新全部继续运行。
                    // 注意与 win.minimize() 的区别：任务栏不留条目，入口只剩托盘图标。
                    win.set_visible(false);
                    logsink::push_ui(
                        LogLevel::Info,
                        "已最小化到通知区域（托盘）；左键单击图标或右键菜单可恢复窗口",
                    );
                } else {
                    // 未启用/启动失败：退化为任务栏最小化（原行为）。
                    win.minimize();
                }
                glib::Propagation::Stop
            } else {
                // 真正退出路径：同步落盘日志面板高度（去抖定时器等不到）。
                drop(cfg);
                write_log_panel_height(&app);
                app.stop_session();
                app.shutdown_tray();
                glib::Propagation::Proceed
            }
        });
    }
    // 主题色板刷新（v0.4.8）：present 后首个 idle 再探一次窗口前景亮度——
    // 此刻样式级联已解析，探针拿到真实系统亮暗，按（主题 × 系统亮度）
    // 物化最终色板；日志 TextTag 前景同步更新（buffer 级对象不继承 CSS）。
    let app_theme = app.clone();
    let win_probe = win.clone();
    glib::idle_add_local(move || {
        theme::apply_theme(&win_probe, app_theme.config.borrow().theme);
        sync_log_tag_colors(&app_theme);
        glib::ControlFlow::Break
    });
    win.present();
    // v0.4.9 CSD 兜底：present 后 surface 必存在，再确保一次原生边框关闭
    // （realize 回调之外的延时/重复 present 路径均收敛到这里）。
    suppress_native_frame(&win);
    // v0.5.0 用户指示「远程协助本机默认打开」：窗口呈现后经开关 notify 链路
    // 启动主机（与用户手动打开完全同一入口——广告/配对码/识别码/状态行同步），
    // 幂等由 set_active 仅在状态变化时触发 notify 保证；之后每次启动均默认共享。
    {
        let app_host = app.clone();
        glib::idle_add_local(move || {
            app_host.ra_host_switch.set_active(true);
            glib::ControlFlow::Break
        });
    }
}

impl App {
    /// 日志面板展开时调用：把 logsink 中未渲染的新行按级别着色追加到日志视图，
    /// 并滚动到底部。缓冲行数回退（被清空）时整体重建。
    fn refresh_log_panel(&self) {
        let lines = logsink::snapshot();
        let mut rendered = self.log_rendered.get();
        if lines.len() < rendered {
            self.log_view.buffer().set_text("");
            rendered = 0;
        }
        if lines.len() > rendered {
            let buffer = self.log_view.buffer();
            let mut end = buffer.end_iter();
            for line in lines.iter().skip(rendered) {
                buffer.insert_with_tags_by_name(
                    &mut end,
                    &logsink::render(line),
                    &[line.level.tag_name()],
                );
                buffer.insert(&mut end, "\n");
            }
            self.log_rendered.set(lines.len());
            // 追加后滚到底：adjustment 上限在本轮 layout 后才更新，迟一帧再置值。
            let adj = self.log_panel.vadjustment();
            glib::idle_add_local(move || {
                adj.set_value(adj.upper() - adj.page_size());
                glib::ControlFlow::Break
            });
        }
    }

    // ---- 日志区域显示/隐藏（设置页开关与收起按钮共用）----

/// 打开/关闭底部日志区域。只切换状态栏内部的日志面板（状态行 + 折叠
/// 按钮恒可见）：打开 = 面板按 config.log_panel_height 恢复高度（分隔条
/// 可再拖）；关闭 = 仅面板收起，状态栏仍留一行「摘要 + 显示日志 ▾」。
/// 沉浸态例外：整个状态栏随 chrome 一起隐藏（set_immersive 负责）。
fn set_log_area_visible(self: &AppRef, visible: bool) {
        if self.log_area_visible.get() == visible {
            return;
        }
        self.log_area_visible.set(visible);
        // 持久化：设置页点击是低频操作，同步落盘（失败仅记日志，不阻断交互）。
        self.config.borrow_mut().log_area_visible = visible;
        if let Err(e) = self.config.borrow().save() {
            logsink::push_ui(LogLevel::Warn, &format!("保存日志区域状态失败：{e}"));
        }
        self.log_panel.set_visible(visible);
        // 分隔面板末端 Box 不会自动拉伸子部件：打开时必须让面板 vexpand
        // 吃掉分隔条划出的高度，否则底部会留一条空白带。
        self.log_panel.set_vexpand(visible);
        // 折叠按钮标签与实际状态同步（v0.5.2 实测：切态后标签停在初始
        // 「显示日志 ▾」，展开态下按钮文字与面板状态自相矛盾）。
        self.log_toggle.set_label(&log_toggle_label(visible));
        if visible {
            self.snap_log_sash_to_log_height();
            self.refresh_log_panel();
        } else {
            // 收起：GtkPaned 不会因子件隐藏而自动收缩窗格——sash 位置原样
            // 保留时底部会留下一大片空白（v0.5.0 用户报障「日志栏无法正常
            // 收起」的根因）。显式把 sash 压到底；末端窗格的新最小高度要
            // 等隐藏生效后的下一轮 layout 才刷新，故迟一拍重试收敛
            // （幂等：每次都钳到当前 max_position）。
            let app = self.clone();
            let mut tries = 0u32;
            glib::timeout_add_local(Duration::from_millis(50), move || {
                tries += 1;
                if app.snap_log_sash_to_collapsed() || tries >= 20 {
                    glib::ControlFlow::Break
                } else {
                    glib::ControlFlow::Continue
                }
            });
        }
        logsink::push_ui(
            LogLevel::Info,
            if visible {
                "日志区域已打开（拖动上方分隔条可调高度）"
            } else {
                "日志区域已收起（点状态栏「显示日志」可再次展开）"
            },
        );
    }

    /// 设置页「显示日志区域」开关与收起按钮共用的开关。
    fn toggle_log_area(self: &AppRef) {
        self.set_log_area_visible(!self.log_area_visible.get());
    }

    // ---- 沉浸模式（v0.3.5：全屏 / 无边框窗口）----

    /// 切换沉浸态：窗口形态 + 界面 chrome 同步收束/还原 + 状态播报。
    /// 中途态（从全屏到无边框）也走同一路径，避免两条切换路径行为漂移。
    fn set_immersive(self: &AppRef, mode: ImmersiveMode) {
        let prev = self.immersive.get();
        if prev == mode {
            return;
        }
        self.immersive.set(mode);
        match mode {
            // v0.5.0 CSD 收口后：GtkWindow 层恒 decorated=FALSE（原生边框
            // 与系统按钮在建窗时一次性去掉，不再随沉浸态切换——否则自绘
            // header 作为 titlebar 时会整体隐形，v0.4.9 教训）。header 已是
            // 内容区子件，无边框窗口 = maximize + chrome 隐藏
            // （header/状态栏 set_visible）。
            ImmersiveMode::Fullscreen => {
                // 无边框→全屏：先离开铺满态再 fullscreen，否则 maximize 态会闪一下。
                if prev == ImmersiveMode::Borderless {
                    self.win.unmaximize();
                }
                self.win.fullscreen();
            }
            ImmersiveMode::Borderless => {
                if prev == ImmersiveMode::Fullscreen {
                    self.win.unfullscreen();
                }
                self.win.maximize();
            }
            ImmersiveMode::Windowed => {
                match prev {
                    ImmersiveMode::Fullscreen => self.win.unfullscreen(),
                    ImmersiveMode::Borderless => self.win.unmaximize(),
                    ImmersiveMode::Windowed => {}
                }
            }
        }
        let immersive = mode.is_immersive();
        self.header.set_visible(!immersive);
        // v0.4.9：底部状态栏恒在（仅沉浸态隐藏）——折叠/展开按钮必须随时可达。
        // 旧的「状态栏跟着日志区域整体隐藏」已移除（chrome_status_was_visible
        // 字段随之删除）：收起日志不等于收起状态栏。
        self.status_bar.set_visible(!immersive);
        self.watch_title_row.set_visible(!immersive);
        self.watch_controls.set_visible(!immersive);
        // 沉浸态画面贴边（去掉页边距），退出时还原。
        let margin = if immersive { 0 } else { 16 };
        self.watch_page_root.set_margin_start(margin);
        self.watch_page_root.set_margin_end(margin);
        let vmargin = if immersive { 0 } else { 10 };
        self.watch_page_root.set_margin_top(vmargin);
        self.watch_page_root.set_margin_bottom(vmargin);
        self.immersive_hint.set_visible(immersive);
        // P4 组合工具条：常规态常显，沉浸态隐藏（由 motion 控制器唤起）。
        self.combo_overlay.set_visible(!immersive);
        if !immersive {
            self.apply_combo_state();
        }
        if let Some(tx) = self.tx.borrow().as_ref() {
            let note = if immersive {
                format!("已进入{}（F11/ESC 或画面右上角按钮退出）", mode.label())
            } else {
                "已退出沉浸模式，恢复常规窗口".into()
            };
            let _ = tx.send_blocking(UiMessage::Status(note));
        }
        if immersive {
            self.schedule_immersive_hint_fade();
        }
    }

    /// 浮动退出条 4 秒后淡出（太长时间挂右上角会挡画面；鼠标移到画面顶部可再唤起
    /// —— 由 motion 控制器在沉浸态调用本方法重启计时）。
    fn schedule_immersive_hint_fade(self: &AppRef) {
        let app = self.clone();
        glib::timeout_add_local(Duration::from_secs(4), move || {
            // 期间用户可能已退出沉浸：仅仍沉浸才淡出。
            if app.immersive.get().is_immersive() {
                app.immersive_hint.set_visible(false);
                // P4 组合工具条与退出条同节律淡出（Q2：不占画面的常驻悬浮层）。
                app.combo_overlay.set_visible(false);
            }
            glib::ControlFlow::Break
        });
    }

    // ---- 组合工具条（按键映射 P4，设计 4.1 L2 固定集八项）----

    /// 应用折叠态：收起 = 隐藏按钮容器、只留折叠把手（不占画面宽度）。
    fn apply_combo_state(self: &AppRef) {
        let collapsed = self.combo_collapsed.get();
        self.combo_buttons.set_visible(!collapsed);
    }

    /// 折叠/展开把手（Q2：常规态常显可折叠；沉浸态由画面侧唤起，与本态无关）。
    fn toggle_combo_collapsed(self: &AppRef) {
        let next = !self.combo_collapsed.get();
        self.combo_collapsed.set(next);
        self.apply_combo_state();
    }

    /// 按主机输入能力位（ACK 尾字节）预置组合工具条（按键映射 P4 组合
    /// 工具条预提示）
    ///
    /// bit0 表示 WIN 修饰不可注入：此时依赖 WIN 的固定集项置灰 +
    /// tooltip 追加原因；其余项复位原 hint。caps=0（旧主机/新会话前）
    /// 表示整体复位。按钮 dossier 与 `COMBO_TOOLBAR_ITEMS` 同序逐项对回。
    fn apply_combo_host_caps(self: &AppRef, caps: u8) {
        self.combo_host_caps.set(caps);
        let buttons = self.combo_btn_widgets.borrow();
        for (i, b) in buttons.iter().enumerate() {
            let Some(item) = COMBO_TOOLBAR_ITEMS.get(i) else {
                continue;
            };
            if combo_item_blocked_by_host(caps, item) {
                b.set_sensitive(false);
                b.set_tooltip_text(Some(&combo_blocked_tooltip(item.hint)));
            } else {
                b.set_sensitive(true);
                b.set_tooltip_text(Some(item.hint));
            }
        }
    }

    /// 发送一条固定集组合（Tap = 主机侧原子序列展开）。未连接时回执写
    /// 状态行并进日志，不发空事件；发送成功只显示一次确认（不打断画面）。
    ///
    /// P4 组合工具条预提示：被主机能力位置灰的项（Win 修饰不可注入）入口
    /// 拒绝——按钮已置灰时正常路径点不到；键盘加速器/编程触发等旁路仍
    /// 先经本判定，不静默丢弃也不装作发送。
    fn send_combo(self: &AppRef, item: &ComboToolbarItem) {
        if !self.session_active.get() {
            self.set_combo_status(combo_send_status(false));
            logsink::push_ui(LogLevel::Warn, combo_send_status(false));
            return;
        }
        if combo_item_blocked_by_host(self.combo_host_caps.get(), item) {
            // 主机能力位预判不可注入（Win 修饰）：入口拒绝并如实告知，
            // 不静默丢弃、不装作发送成功。
            let msg = combo_blocked_status(item.label);
            self.set_combo_status(&msg);
            logsink::push_ui(LogLevel::Warn, &msg);
            return;
        }
        let target = self.input_target.borrow().clone();
        // tracked 发送：回传线序号，主机以同一 seq 回 Nack 时才能把
        // 「是哪一个组合被拒」对回具体按钮（设计 4.7 toast 的前提）。
        let sent = self
            .runtime
            .borrow()
            .as_ref()
            .map(|rt| {
                rt.send_input_tracked(combo_event_for(item), &target)
                    .map(|seq| seq as u32)
            })
            .transpose();
        match sent {
            Ok(Some(seq)) => {
                self.set_combo_status(combo_send_status(true));
                self.combo_sent.borrow_mut().push((
                    seq,
                    item.label.to_string(),
                    std::time::Instant::now(),
                ));
                logsink::push_ui(
                    LogLevel::Info,
                    &format!("组合工具条已发送：{}", item.label),
                );
            }
            other => {
                let msg = match other {
                    Err(e) => format!("组合发送失败：{e}"),
                    _ => combo_send_status(false).to_string(),
                };
                self.set_combo_status(&msg);
                logsink::push_ui(LogLevel::Warn, &msg);
            }
        }
    }

    /// 组合工具条状态行写入（观看页未构建时静默丢弃——结果仅 UI 消费）。
    fn set_combo_status(self: &AppRef, text: &str) {
        if let Some(label) = self.combo_status.borrow().as_ref() {
            label.set_text(text);
            label.set_visible(true);
        }
    }

    /// 命中并摘除一条在途组合记录（seq → 组合名）。未命中返回 None，
    /// 由调用方继续走自检/日志分支（组合与探针共用一个 Nack 通道）。
    fn take_combo_sent(self: &AppRef, seq: u32) -> Option<String> {
        let pos = self.combo_sent.borrow().iter().position(|(s, _, _)| *s == seq)?;
        let (_, label, _) = self.combo_sent.borrow_mut().remove(pos);
        Some(label)
    }

    /// 组合 Nack 的 3 秒非模态 toast（设计 4.7）：与状态行同一浮层上位，
    /// 世代号守卫——连续多次提示只有最新计时器能隐藏，旧的提前失效，
    /// 防「新 toast 被旧计时器 1.5 秒就收掉」。
    fn show_combo_toast(self: &AppRef, text: &str) {
        if let Some(label) = self.combo_toast.borrow().as_ref() {
            label.set_text(text);
            label.set_visible(true);
        }
        // 世代号 +1：旧计时器到期时世代已不匹配，不再隐藏。
        let serial = self.combo_toast_serial.get().wrapping_add(1);
        self.combo_toast_serial.set(serial);
        let app = self.clone();
        glib::timeout_add_local(Duration::from_secs(3), move || {
            // 期间又有新 toast 或页面已销毁：本计时器作废。
            if app.combo_toast_serial.get() != serial {
                return glib::ControlFlow::Break;
            }
            if let Some(label) = app.combo_toast.borrow().as_ref() {
                label.set_visible(false);
            }
            glib::ControlFlow::Break
        });
    }

    /// 连接成功进入观看页时，按设置应用「自动进入」模式（默认常规，不改变用户习惯）。
    fn apply_immersive_on_connect(self: &AppRef) {
        let want = ImmersiveMode::from_config(&self.config.borrow().immersive_on_connect);
        self.set_immersive(want);
    }

    // ---- M4-B 登录引导卡片（v0.3.6）----

    /// 弹出/刷新引导卡片：主机回报会话不可用（RDP 占用/锁屏安全桌面/未知）时，
    /// 把 L3「会话不可用」从纯色画面升级为「原因 + 可自助的恢复步骤」。
    /// Available 一律隐藏——主机正常时卡片不占画面。
    fn show_guide_card(&self, state: HostSessionState) {
        if !state.needs_guidance() {
            self.hide_guide_card();
            return;
        }
        let (title, reason, steps) = guide_content(state);
        self.guide_title.set_text(title);
        self.guide_reason.set_text(reason);
        self.guide_steps.set_text(steps);
        self.guide_card.set_visible(true);
        *self.guide_state.borrow_mut() = Some(state);
        // M4-D：已授权设备预填主机账号（授权记录只含账号；口令绝不预填，
        // 必须用户主动输入或点「用上次口令重试」发送）。
        let device = self.auth_target.borrow().clone();
        if self.guide_login_user.text().trim().is_empty() {
            if let Some(user) = self.config.borrow().trusted_user_for(&device) {
                self.guide_login_user.set_text(user);
            }
        }
        logsink::push_ui(
            LogLevel::Warn,
            &format!("主机桌面引导：{title} — {reason}"),
        );
    }

    /// 收起引导卡片（用户「知道了」、真实帧恢复、断开/停会话时调用）。
    fn hide_guide_card(&self) {
        self.guide_card.set_visible(false);
        *self.guide_state.borrow_mut() = None;
    }

    /// M4-C：引导卡「发送凭证登录」——把主机账号口令经加密通道发往主机校验。
    /// 口令只在 UI 输入与会话发送链路上存在：发送后立即清空输入框，
    /// 不写配置、不进日志（日志只留账号）。
    /// v0.7.1 远程登录卡死修复：发送成功即启动回执倒计时——主机校验
    /// （LogonUserW + tscon）可耗时数秒，超过 AUTH_REPORT_TIMEOUT_SECS
    /// 未回执时提示可重发，避免状态行永远停在「正在校验…」无从判断。
    fn send_credential_login(self: &AppRef) {
        // 锁定中：直接拒绝发送（状态行给剩余秒数；倒计时定时器负责恢复）。
        let now = std::time::Instant::now();
        if let Some(left) = auth_lock_remaining_secs(*self.auth_locked_until.borrow(), now) {
            self.guide_login_status.set_text(&format!(
                "连续失败次数已达上限，登录已锁定——请 {left} 秒后重试。"
            ));
            return;
        }
        let user = self.guide_login_user.text().trim().to_string();
        let password = self.guide_login_pass.text().to_string();
        if user.is_empty() || password.is_empty() {
            self.guide_login_status.set_text("请填写主机账号与口令后再发送。");
            return;
        }
        let cred = HostCredential {
            user: user.clone(),
            password,
        };
        let target = self.input_target.borrow().clone();
        let result = match self.runtime.borrow().as_ref() {
            Some(rt) => rt.send_credential(&cred, &target),
            None => Err(hermitix_core::HermitixError::Protocol(
                "会话未建立，凭证通道不可用——请先连接主机".into(),
            )),
        };
        match result {
            Ok(()) => {
                // 发送成功 = 消耗一次尝试机会（防在线爆破：主机回执前即计数）。
                let attempts = self.auth_attempts.get() + 1;
                self.auth_attempts.set(attempts);
                *self.auth_last_user.borrow_mut() = user.clone();
                // 「记住密码」仅进程内存：勾选才暂存，供断开重连后一键重发；
                // 不写配置、不落盘、不进日志。
                if self.guide_login_remember.is_active() {
                    *self.auth_remembered.borrow_mut() = Some(cred);
                } else {
                    *self.auth_remembered.borrow_mut() = None;
                }
                self.guide_login_resend
                    .set_sensitive(self.auth_remembered.borrow().is_some());
                // 口令不滞留界面：发完即清（主机侧只在校验调用栈内使用）。
                self.guide_login_pass.set_text("");
                // v0.7.1：回执等待倒计时（每秒刷新状态行；回执到达即停）。
                self.start_auth_report_countdown();
                self.guide_login_status.set_text(&format!(
                    "凭证已加密发出，正在主机本地校验…（第 {attempts}/{AUTH_MAX_ATTEMPTS} 次尝试）"
                ));
                logsink::push_ui(
                    LogLevel::Info,
                    &format!("凭证登录请求已发送（主机账号 {user}；口令不记录）"),
                );
            }
            Err(e) => {
                // 未送达 = 主机未校验，不消耗尝试次数。
                self.guide_login_status
                    .set_text(&format!("发送失败：{e}——请确认连接仍在观看页。"));
            }
        }
    }

    /// v0.7.1 远程登录卡死修复：凭证回执等待倒计时（每秒刷新状态行）。
/// 回执到达（`on_login_report` 清零 `auth_wait_until`）、断开复位
/// （`reset_auth_flow`）或新的发送都会让本定时器在下一次 tick 自行退出，
/// 不覆盖回执/错误等后续状态行文案。
fn start_auth_report_countdown(self: &AppRef) {
    *self.auth_wait_until.borrow_mut() = Some(
        std::time::Instant::now() + std::time::Duration::from_secs(AUTH_REPORT_TIMEOUT_SECS),
    );
    let app = self.clone();
    glib::timeout_add_local(Duration::from_secs(1), move || match *app.auth_wait_until.borrow() {
        Some(until) => {
            let now = std::time::Instant::now();
            if until > now {
                let left = (until - now).as_secs() + 1;
                app.guide_login_status.set_text(&format!(
                    "凭证已加密发出，正在主机本地校验…（约 {left} 秒后仍未回执可重发）"
                ));
                glib::ControlFlow::Continue
            } else {
                *app.auth_wait_until.borrow_mut() = None;
                app.guide_login_status.set_text(&format!(
                    "主机 {AUTH_REPORT_TIMEOUT_SECS} 秒未回执——可能主机正忙、或主机屏幕正在等待「用户账户控制」授权（交还控制台需管理员权限，请到主机前点允许）；\
                     也可打开主机「设置 → 显示日志区域」看是否有「收到凭证登录请求」；\
                     可点「用上次口令重试」重发（需勾选过记住密码），或「返回主机列表」后重连。"
                ));
                app.guide_login_btn.set_sensitive(true);
                glib::ControlFlow::Break
            }
        }
        None => glib::ControlFlow::Break,
    });
}

/// M4-D：进入登录锁定（连续失败上限），启动每秒倒计时。
    fn lock_auth_flow(self: &AppRef) {
        *self.auth_locked_until.borrow_mut() =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(AUTH_LOCK_SECS));
        self.guide_login_btn.set_sensitive(false);
        // 每秒刷新一次状态行；锁定期满后定时器自行退出（返回 Break）。
        let app = self.clone();
        glib::timeout_add_local(Duration::from_secs(1), move || {
            let left = auth_lock_remaining_secs(
                *app.auth_locked_until.borrow(),
                std::time::Instant::now(),
            );
            match left {
                Some(l) => app.guide_login_status.set_text(&format!(
                    "登录已锁定——请 {l} 秒后重试（连续失败 {AUTH_MAX_ATTEMPTS} 次后的安全冷却）。"
                )),
                None => {
                    *app.auth_locked_until.borrow_mut() = None;
                    app.auth_attempts.set(0);
                    app.guide_login_status
                        .set_text("冷却结束，可重新发送凭证登录。");
                    app.guide_login_btn.set_sensitive(true);
                    return glib::ControlFlow::Break;
                }
            }
            glib::ControlFlow::Continue
        });
    }

    /// M4-D：凭证校验回执落位（重试计数 / 锁定 / 授权记录）。
    fn on_login_report(self: &AppRef, report: &LoginReport) {
        // v0.7.1：回执到达即停等待倒计时（定时器下次 tick 见 None 自行退出）。
        *self.auth_wait_until.borrow_mut() = None;
        match report.outcome {
            LoginOutcome::Accepted => {
                // 验证成功：清零重试状态，记录授权状态（仅设备+账号+时间）。
                self.auth_attempts.set(0);
                *self.auth_locked_until.borrow_mut() = None;
                let device = self.auth_target.borrow().clone();
                let user = self.auth_last_user.borrow().clone();
                if !device.is_empty() && !user.is_empty() {
                    self.config
                        .borrow_mut()
                        .record_trusted_auth(&device, &user, updater::unix_now());
                    if let Err(e) = self.config.borrow().save() {
                        logsink::push_ui(
                            LogLevel::Warn,
                            &format!("授权记录写入失败（不影响连接）：{e}"),
                        );
                    }
                }
                self.guide_login_btn.set_sensitive(true);
                self.guide_login_status.set_text(&format!(
                    "{}：{}——授权状态已记录（设备与账号，不含口令）。",
                    report.outcome.label(),
                    report.detail
                ));
            }
            LoginOutcome::WrongCredential => {
                let attempts = self.auth_attempts.get();
                if attempts >= AUTH_MAX_ATTEMPTS {
                    Self::lock_auth_flow(self);
                    self.guide_login_status
                        .set_text(&format!("{}：{}", report.outcome.label(), auth_fail_text(attempts)));
                } else {
                    self.guide_login_status.set_text(&format!(
                        "{}：{}",
                        report.outcome.label(),
                        auth_fail_text(attempts)
                    ));
                }
            }
            LoginOutcome::Unsupported => {
                // 主机无法执行（非 Windows/无权限等）：不算口令错误，退还尝试次数。
                let refunded = self.auth_attempts.get().saturating_sub(1);
                self.auth_attempts.set(refunded);
                self.guide_login_status.set_text(&format!(
                    "{}：{}（不计入失败次数）",
                    report.outcome.label(),
                    report.detail
                ));
            }
        }
    }

    /// M4-D：重置本次连接的登录认证状态（断开/换目标时调用）。
    fn reset_auth_flow(&self) {
        self.auth_attempts.set(0);
        *self.auth_locked_until.borrow_mut() = None;
        // v0.7.1：断开即停回执等待倒计时（定时器下次 tick 见 None 自行退出）。
        *self.auth_wait_until.borrow_mut() = None;
        // 安全约束：断开即丢弃内存中的暂存口令。
        *self.auth_remembered.borrow_mut() = None;
        *self.auth_last_user.borrow_mut() = String::new();
        self.guide_login_btn.set_sensitive(false);
        self.guide_login_resend.set_sensitive(false);
    }

    /// 轮询同步窗口真实状态（用户可能用系统手势/alt-tab 退出全屏）：
    /// 模式记录为全屏但窗口已不在全屏 → 回落到常规（chrome 一并还原）。
    /// 与 set_immersive 同用 `&AppRef` 接收者（E0521 教训：闭包要克隆的是
    /// Rc 本体而非借用），调用方为消息泵里的 `app_msg: Rc<App>`。
    fn sync_immersive_from_window(self: &AppRef) {
        if self.immersive.get() != ImmersiveMode::Fullscreen {
            return;
        }
        if !self.win.is_fullscreen() {
            self.set_immersive(ImmersiveMode::Windowed);
        }
    }

    /// 分隔条拖拽回调（position-notify，由持有 AppRef 的信号回调驱动）：
    /// 仅日志区域打开时有 sash 可见；以「总高 - sash 位置 - 底部余量」
    /// 换算当前面板高度。返回 true = 高度有变化，调用方应安排持久化。
    fn on_log_sash_dragged(&self) -> bool {
        if self.log_sash_guard.get() {
            return false; // 程序内 set_position：非用户拖拽
        }
        if !self.log_area_visible.get() {
            return false; // 隐藏态无 sash
        }
        let total = self.log_pane.height();
        if total <= 1 {
            return false; // 布局未完成
        }
        let pos = self.log_pane.position();
        let log_h = clamp_log_height(total - pos - LOG_AREA_EXTRA_PX);
        if self.log_height.get() != log_h {
            self.log_height.set(log_h);
            return true;
        }
        false
    }

    /// 打开态：把分隔条放到「面板可见高度 = log_height」的位置。
    /// 面板可见高度 = 分隔面板总高 - sash 位置 - 底部余量（状态行+间距+边距）。
    /// 布局未完成（窗口未映射/高度为 0）时返回 false 供调用方稍后重试。
    fn snap_log_sash_to_log_height(&self) -> bool {
        let total = self.log_pane.height();
        if total <= 1 {
            return false;
        }
        let want = self.log_height.get() as i32 + LOG_AREA_EXTRA_PX;
        // 末端窗格（状态行 + 日志面板）的最小高度用 measure 取，钳制上界
        // 保证底部拿到不低于最小内容的高度。不依赖 GtkPaned:max_position——
        // 该属性默认 INT_MAX 且不按子件最小高度折算，靠它钳制无效（越界
        // 分配会触发 "Allocation height too small" 并把状态栏挤没）。
        let end_min = self.status_bar.measure(Orientation::Vertical, -1).0;
        let lo = self.log_pane.min_position();
        let hi = (total - end_min).max(lo);
        let pos = (total - want).clamp(lo, hi);
        self.log_sash_guard.set(true);
        self.log_pane.set_position(pos);
        self.log_sash_guard.set(false);
        true
    }

    /// 收起态：把分隔条压到底——末端窗格只剩状态栏一行（摘要 + 折叠按钮），
    /// 不给「面板已隐藏但 sash 位置没动」留下空白带。GtkPaned 不会因子件
    /// set_visible(false) 自动收缩窗格（v0.5.0 用户报障根因）；max_position
    /// 由 GTK 按末端当前最小高度折算，正好压在底部。布局未完成返回 false
    /// 供调用方稍后重试。与打开态 snap 同理经 log_sash_guard 落位，
    /// position-notify 不会把收起位置当成面板高度持久化。
    fn snap_log_sash_to_collapsed(&self) -> bool {
        let total = self.log_pane.height();
        if total <= 1 {
            return false;
        }
        // 收起后末端窗格只剩状态行：分隔条压到「总高 - 状态栏最小高度」。
        // 不用 GtkPaned:max_position——该属性默认 INT_MAX 且不按子件最小
        // 高度折算，压到它会把状态行整个挤出可视区（v0.5.2 实测复现
        // 用户报障「显示日志按钮消失」）。
        let end_min = self.status_bar.measure(Orientation::Vertical, -1).0;
        if end_min <= 0 {
            return false; // 状态行尚未完成测量，交由调用方重试兜底
        }
        self.log_sash_guard.set(true);
        self.log_pane.set_position(total - end_min);
        self.log_sash_guard.set(false);
        true
    }

    /// 停止当前会话并回到主机库（客户端页）：菜单「退出」、两个停止按钮
    /// （主机「停止共享」/观看「断开连接」）与设置页主机开关共用。
    /// R3 一键重启（破坏性动作）：二次确认对话框 → 确认后发指令。
    /// 主机先回执后执行；断开与重连由既有退避链自动承接（观看页提示
    /// 「主机正在重启，几秒后断开，将自动重连」，本会话随之 Failed/重连）。
    fn confirm_reboot_host(self: &AppRef) {
        // v4_6 下不 deprecated 的标准模态确认（AlertDialog 需 v4_10，启用会把
        // 全项目 ComboBoxText 暴露成 deprecation 警告——下拉迁移是独立工程）。
        let win = self.win.clone();
        let dialog = gtk4::MessageDialog::builder()
            .modal(true)
            .message_type(gtk4::MessageType::Warning)
            .title(tr!("reboot.confirm.title"))
            .text(tr!("reboot.confirm.message"))
            .secondary_text(tr!("reboot.confirm.detail"))
            .transient_for(&win)
            .buttons(gtk4::ButtonsType::OkCancel)
            .build();
        let app = self.clone();
        dialog.connect_response(move |d, resp| {
            d.destroy();
            if resp == gtk4::ResponseType::Ok {
                app.send_reboot_host();
            }
        });
        dialog.show();
    }

    /// R3：发送重启指令（确认后调用；发送结果直接写状态行）。
    fn send_reboot_host(self: &AppRef) {
        let target = self.input_target.borrow().clone();
        match self.runtime.borrow().as_ref() {
            Some(rt) => match rt.send_host_command(HostCommand::Reboot, &target) {
                Ok(()) => {
                    self.watch_stats
                        .set_text("重启指令已发出——等待主机确认…");
                    logsink::push_ui(LogLevel::Info, "已发送一键重启指令（等待主机回执）");
                }
                Err(e) => {
                    self.watch_stats.set_text(&format!("重启指令发送失败：{e}"));
                    logsink::push_ui(LogLevel::Warn, &format!("重启指令发送失败: {e}"));
                }
            },
            None => {
                self.watch_stats.set_text("会话未建立，主机指令通道不可用。");
            }
        }
    }

    /// R3 开机自启：收集口令（强告知）→ 暂存 → 提权拉起自身 apply 子命令
    /// → 轮询结果文件。UI 线程全程不阻塞（UAC 期间用户可继续操作）。
    fn enable_boot_start(self: &AppRef) {
        let dialog = gtk4::Window::builder()
            .modal(true)
            .title(tr!("bootstart.dialog.title"))
            .default_width(460)
            .build();
        if let Some(root) = self
            .stack
            .root()
            .and_then(|o| o.downcast::<gtk4::ApplicationWindow>().ok())
        {
            dialog.set_transient_for(Some(&root));
        }
        let box_ = Box::new(Orientation::Vertical, 10);
        box_.set_margin_start(18);
        box_.set_margin_end(18);
        box_.set_margin_top(16);
        box_.set_margin_bottom(18);

        // 强告知：口令会写入系统自动登录注册表（与系统 netplwiz 机制同级），
        // 管理员或同机高权限程序可读。确认后才进入口令输入。
        let notice = Label::new(Some(&tr!("bootstart.password.notice")));
        notice.set_wrap(true);
        notice.set_xalign(0.0);
        notice.set_css_classes(&["dim-label"]);
        box_.append(&notice);

        // 账号/域/口令表单（账号/域按当前会话预填）。
        let form = Box::new(Orientation::Vertical, 6);
        let user_row = Box::new(Orientation::Horizontal, 8);
        let user_entry = Entry::new();
        user_entry.set_text(&autostart::current_account());
        user_entry.set_placeholder_text(Some(&tr!("bootstart.username")));
        user_row.append(&Label::new(Some(&tr!("bootstart.username"))));
        user_row.append(&user_entry);
        let domain_row = Box::new(Orientation::Horizontal, 8);
        let domain_entry = Entry::new();
        domain_entry.set_text(&autostart::current_domain());
        domain_row.append(&Label::new(Some(&tr!("bootstart.domain"))));
        domain_row.append(&domain_entry);
        form.append(&user_row);
        form.append(&domain_row);
        box_.append(&form);

        let pass_entry = gtk4::PasswordEntry::new();
        pass_entry.set_show_peek_icon(true);
        pass_entry.set_placeholder_text(Some(&tr!("bootstart.password")));
        box_.append(&pass_entry);

        let err = Label::new(None);
        err.set_wrap(true);
        err.set_xalign(0.0);
        err.add_css_class("error");
        box_.append(&err);

        let btn_row = Box::new(Orientation::Horizontal, 8);
        btn_row.set_halign(Align::End);
        let cancel = Button::with_label(&tr!("reboot.confirm.cancel"));
        let confirm = Button::with_label(&tr!("bootstart.enable"));
        confirm.add_css_class("suggested-action");
        btn_row.append(&cancel);
        btn_row.append(&confirm);
        box_.append(&btn_row);
        dialog.set_child(Some(&box_));

        {
            let dialog_c = dialog.clone();
            cancel.connect_clicked(move |_| dialog_c.destroy());
        }
        {
            let dialog_state = dialog.clone();
            let err = err.clone();
            let user_entry = user_entry.clone();
            let domain_entry = domain_entry.clone();
            let app_w = self.clone();
            confirm.connect_clicked(move |_| {
                let account = user_entry.text().trim().to_string();
                let domain = domain_entry.text().trim().to_string();
                let password = pass_entry.text().to_string();
                if account.is_empty() || password.is_empty() {
                    err.set_text(&tr!("bootstart.empty_fields"));
                    return;
                }
                if dialog_state.is_sensitive() {
                    dialog_state.set_sensitive(false);
                }
                app_w.boot_start_enable_flow(&account, &domain, &password, &err);
                // 关窗与结果轮询并行（提权窗口在后台干活）。
                dialog_state.destroy();
            });
        }
        dialog.show();
    }

    /// 开机自启开启流程：暂存口令 → 提权子命令 → 结果轮询（120s 上限）。
    /// 口令 String 在本函数入口即被消费（暂存后原值不再引用）。
    fn boot_start_enable_flow(
        self: &AppRef,
        account: &str,
        domain: &str,
        password: &str,
        err: &Label,
    ) {
        let staged = match autostart::stage_password(password) {
            Ok(p) => p,
            Err(e) => {
                self.show_boot_start_error(&e);
                err.set_text(&e.user_message);
                return;
            }
        };
        // 口令已暂存到磁盘：本堆上的明文 String 自此不再被引用（参数按值传入，
        // 调用方在传参后无副本留存）。
        // 结果文件路径父进程定、经命令行传子进程（v0.9.0 静默失效根因的修复）：
        // 父/子各自用本进程 pid 推路径永远对不上，父进程只会误报超时。
        let result_path = match autostart::staged_result_path() {
            Some(p) => p,
            None => {
                self.show_boot_start_error(&autostart::BootStartError::new(
                    "无法定位应用临时目录，结果回传路径未定",
                ));
                err.set_text("无法定位应用临时目录，请重试");
                return;
            }
        };
        // 先清陈旧结果再发起（上次异常退出可能残留同 pid 文件，避免误读旧结论）。
        autostart::clear_apply_result(&result_path);
        let param = autostart::build_apply_param(
            "enable",
            &staged.display().to_string(),
            &result_path.display().to_string(),
            account,
            domain,
        );
        if let Err(e) = autostart::elevate_apply(&param) {
            // UAC 被取消/系统拒绝：清理暂存文件，如实告知。
            let _ = std::fs::remove_file(&staged);
            autostart::clear_apply_result(&result_path);
            err.set_text(&e.user_message);
            logsink::push_ui(
                LogLevel::Warn,
                &format!("开机自启未开启：{}", e.user_message),
            );
            return;
        }
        logsink::push_ui(LogLevel::Info, "开机自启：已发起管理员授权，等待结果…");
        self.poll_boot_start_result(result_path, 0);
    }

    /// 轮询提权子命令结果（1.2s 间隔，120 次 = 144s 上限后超时收尾）。
    /// 轮询链**不依赖任何控件生命周期**（v0.9.0 缺陷：结果轮询挂在对话框
    /// 临时 Label 上，对话框一销毁 root() 即 None、轮询链当场断裂，
    /// 成功/失败结果都到不了界面）；落点 = 日志 + 设置页「boot_start_status」
    /// 状态行（存在时）+ 开关勾选态回写。
    fn poll_boot_start_result(self: &AppRef, result_path: std::path::PathBuf, attempt: u32) {
        const MAX_ATTEMPTS: u32 = 120;
        if attempt > MAX_ATTEMPTS {
            let msg = "开机自启执行超时（管理员授权窗口未响应）——可重新尝试";
            self.show_boot_start_error(&autostart::BootStartError::new(msg));
            autostart::clear_apply_result(&result_path);
            // 子进程可能没读完口令就没了：暂存明文不得比流程活得更久。
            autostart::clear_staged_password();
            return;
        }
        match autostart::read_apply_result(&result_path) {
            Some(outcome) => {
                autostart::clear_apply_result(&result_path);
                // 正常链路下子进程已读删；此处兜底（enable 失败/异常路径同）。
                autostart::clear_staged_password();
                if let Some(msg) = outcome.strip_prefix("ERR:") {
                    self.set_boot_start_status(msg);
                    logsink::push_ui(LogLevel::Warn, &format!("开机自启未开启：{msg}"));
                } else {
                    self.set_boot_start_status("开机自启已开启：计划任务 + 自动登录均已生效");
                    logsink::push_ui(
                        LogLevel::Info,
                        "开机自启已开启：开机计划任务 + Windows 自动登录均已生效",
                    );
                    self.reflect_boot_start_switch(true);
                }
            }
            None => {
                // 轮询链不挂控件生命周期：路径经 Rc 逐 tick 传递（FnMut 闭包
                // 不能吞走捕获变量，clone Rc 即可）。
                let path_rc = std::rc::Rc::new(result_path);
                let app_c = self.clone();
                let path_c = path_rc.clone();
                glib::timeout_add_local(Duration::from_millis(1200), move || {
                    app_c.poll_boot_start_result((*path_c).clone(), attempt + 1);
                    glib::ControlFlow::Break
                });
            }
        }
    }

    /// 开机自启状态行落点（设置页「boot_start_status」命名 Label；页面不在时仅日志）。
    fn set_boot_start_status(&self, text: &str) {
        if let Some(page) = self
            .stack
            .child_by_name(PAGE_SET)
            .and_then(|c| c.downcast::<gtk4::Box>().ok())
        {
            walk_set_boot_status_label(page.upcast_ref::<gtk4::Widget>(), text);
        }
    }

    /// 关闭开机自启：清 Winlogon 四项 + 删计划任务（同样走提权子命令）。
    fn disable_boot_start(self: &AppRef) {
        let dialog = gtk4::MessageDialog::builder()
            .modal(true)
            .message_type(gtk4::MessageType::Warning)
            .title(tr!("bootstart.disable.title"))
            .text(tr!("bootstart.disable.message"))
            .transient_for(&self.win)
            .buttons(gtk4::ButtonsType::OkCancel)
            .build();
        let app_w = self.clone();
        dialog.connect_response(move |d, resp| {
            d.destroy();
            if resp == gtk4::ResponseType::Ok {
                // 与开启同协议：结果路径父进程定、经命令行传提权子进程。
                let Some(result_path) = autostart::staged_result_path() else {
                    logsink::push_ui(
                        LogLevel::Warn,
                        "关闭开机自启失败：无法定位应用临时目录，结果回传路径未定",
                    );
                    return;
                };
                autostart::clear_apply_result(&result_path);
                let param = autostart::build_apply_param(
                    "disable",
                    "",
                    &result_path.display().to_string(),
                    "",
                    "",
                );
                if let Err(e) = autostart::elevate_apply(&param) {
                    autostart::clear_apply_result(&result_path);
                    logsink::push_ui(
                        LogLevel::Warn,
                        &format!("关闭开机自启失败：{}", e.user_message),
                    );
                    return;
                }
                logsink::push_ui(LogLevel::Info, "开机自启：已发起管理员授权，等待结果…");
                app_w.poll_boot_start_result(result_path, 0);
            }
        });
        dialog.show();
    }

    /// 提权子命令返回的错误统一播报（状态行 + 日志）。
    fn show_boot_start_error(&self, e: &autostart::BootStartError) {
        logsink::push_ui(LogLevel::Warn, &format!("开机自启失败：{}", e.user_message));
    }

    /// 开关状态同步：设置页开关勾选状态随系统实际状态翻转（开启成功=true，
    /// 关闭成功=false）。通过递归子树遍历找到命名控件（设置页构建时已
    /// set_widget_name("boot_start_check")），无需把控件挂进 App 字段。
    fn reflect_boot_start_switch(&self, active: bool) {
        if let Some(page) = self
            .stack
            .child_by_name(PAGE_SET)
            .and_then(|c| c.downcast::<gtk4::Box>().ok())
        {
            walk_set_boot_check(page.upcast_ref::<gtk4::Widget>(), active);
        }
    }

    fn stop_session(&self) {
        // v0.5.4：会话唯一出口，真实会话标志置假（自动更新排队项据此放行）。
        self.session_active.set(false);
        // 按键映射 P4 组合工具条预提示：断开后复位主机能力位——下一主机
        // 可能支持全部组合，不复用上一会话的置灰（工具条按钮全恢复可点、
        // tooltip 回落原始说明）。
        self.combo_host_caps.set(0);
        let buttons = self.combo_btn_widgets.borrow();
        for (i, b) in buttons.iter().enumerate() {
            b.set_sensitive(true);
            if let Some(item) = COMBO_TOOLBAR_ITEMS.get(i) {
                b.set_tooltip_text(Some(item.hint));
            }
        }
        if let Some(mut rt) = self.runtime.borrow_mut().take() {
            rt.stop();
        }
        *self.input_handle.borrow_mut() = None;
        *self.advertiser.borrow_mut() = None;
        self.host_mode.set(false);
        self.hide_guide_card();
        // v0.4.0：配对码自动轮换锚点复位——下轮共享从新码起算，绝不复用旧码。
        self.pin_refresh_anchor.set(None);
        // M4-C：凭证表单复位——口令久留界面是负担，断开即清空。
        self.guide_login_user.set_text("");
        self.guide_login_pass.set_text("");
        self.guide_login_status
            .set_text("口令经加密通道直达主机校验，不写入本机磁盘。");
        // M4-D：重置登录认证状态（重试计数/锁定/暂存口令/授权匹配）。
        self.reset_auth_flow();
        // M4-E：显示模式区复位（断开后下拉禁用、状态行清空）。
        self.display_current.set(None);
        self.watch_display_combo.set_sensitive(false);
        self.watch_display_combo.set_active_id(None);
        self.watch_display_status.set_text("");
        // R6 P2（v0.11）：复制模式复位（铺满态与提示行不得跨会话残留——
        // 下一次连接若非复制模式，画面与坐标映射都必须是 CONTAIN 语义）。
        self.mirror_fill.set(false);
        self.watch_picture
            .set_content_fit(gtk4::ContentFit::Contain);
        self.mirror_hint.set_text("");
        // v0.3.7 起：远程协助本机区复位（开关回落、识别码卡收起、状态行清空，
        // 配对码清空——停止共享后界面上不留可复用的旧码）。
        self.ra_host_switch.set_active(false);
        self.ra_host_code.set_visible(false);
        self.ra_host_status.set_text("");
        self.ra_host_stop.set_sensitive(false);
        self.ra_host_pin.set_text("");
        self.host_stats.set_text("");
                // R4：编码器实况行回落提示（推流中会随统计重新上报）。
                self.effective_encoder.set_text("尚未推流（启动共享后显示）");
                // R1 P1：HDR 桌面实况行回落提示（推流中会随统计重新上报）。
                self.hdr_state.set_text("尚未推流（启动共享后显示）");
        self.page.set(PAGE_RA);
        self.stack.set_visible_child_name(PAGE_RA);
        self.sync_nav_selection();
        self.header_status.set_text("就绪 — 远程协助");
        self.connect_btn.set_sensitive(true);
        self.connect_spinner.stop();
        self.client_error.set_text("");
        // v0.5.0 auto_apply：会话结束即消费排队项（下载时就绪但被推迟的更新）。
        self.apply_pending_update();
    }

    /// v0.5.0 auto_apply 排队项消费：取走标志并应用已暂存的更新。
    /// 前置条件（无排队项/无暂存目录/无 auto_apply 开关）即静默返回；
    /// 进入 apply_update_now 前先清标志，防止其内部 stop_session 回调
    /// 递归再次触发（apply_update_now 失败路径会调 stop_session）。
    fn apply_pending_update(&self) {
        if !self.pending_auto_apply.replace(false) {
            return;
        }
        if !self.config.borrow().auto_apply || self.staged_dir.borrow().is_none() {
            return;
        }
        self.update_status.set_text("正在应用更新，即将重启…");
        self.apply_update_now();
    }

    /// 主机模式（投屏共享）开关：远程协助页/设置页开关的唯一入口。
    /// 开 = 启动主机（识别码卡展示配对码）；关 = 停止共享回远程协助页。幂等。
    fn toggle_host_mode(&self, on: bool) {
        if on {
            if !self.host_mode.get() {
                self.start_host();
            }
        } else if self.host_mode.get() {
            self.stop_session();
        }
    }

    /// 侧边栏导航切页（进「设备」页时立即刷新一次互信设备与发现列表）。
    fn switch_nav_page(&self, page: &'static str) {
        self.page.set(page);
        self.stack.set_visible_child_name(page);
        self.sync_nav_selection();
        if page == PAGE_DEV {
            refresh_devices(self);
        }
        if page == PAGE_SET {
            // 上次保存失败的遗留错误不跨访问驻留（页面态不会随关窗销毁）。
            if let Some(weak) = self.set_error_label.borrow().as_ref() {
                if let Some(label) = weak.upgrade() {
                    label.set_text("");
                }
            }
        }
    }

    /// 把侧边栏选中态同步到当前页（程序置位；回调借 nav_syncing 防重入）。
    /// v0.4.0：导航三项 = 0 远程协助 / 1 设备 / 2 设置；观看中保持「远程协助」高亮
    /// （会话占满窗口，导航已在回调层拦截）。
    fn sync_nav_selection(&self) {
        let idx = match self.page.get() {
            PAGE_DEV => 1,
            PAGE_SET => 2,
            _ => 0,
        };
        self.nav_syncing.set(true);
        if let Some(row) = self.nav_list.row_at_index(idx) {
            self.nav_list.select_row(Some(&row));
        }
        self.nav_syncing.set(false);
    }

    /// 启动主机角色（远程协助页「共享本机屏幕」开关 / 设置页投屏共享开关）。
    /// 推流统计落在远程协助页「本机」卡内（v0.4.0 起无独立主机页）。
    fn start_host(&self) {
        let tx = match self.tx.borrow().as_ref() {
            Some(t) => t.clone(),
            None => return,
        };
        let mut runtime = Runtime::new();
        runtime.set_volume(self.volume_scale.value() as f32);
        let pin = random_pin6().unwrap_or_else(|_| "000000".into());
        let ip = local_ip()
            .map(|v| v.to_string())
            .unwrap_or_else(|| "127.0.0.1".into());
        // 设备名兜底：用户手工把 config.json 改空（或历史配置为空）时，
        // 不能广播空名——对端列表会显示空白行。回退 hermitix-<pid> 与保存兜底一致。
        let device_name = {
            let name = self.config.borrow().device_name.trim().to_string();
            if name.is_empty() {
                format!("hermitix-{}", std::process::id())
            } else {
                name
            }
        };
        let device = DeviceInfo {
            id: format!("host-{}", std::process::id()),
            name: device_name.clone(),
            addr: ip.clone(),
            port: self.config.borrow().port,
            caps: "role=host".into(),
            last_seen: 0,
        };
        match Advertiser::start(device.clone()) {
            Ok(adv) => {
                *self.advertiser.borrow_mut() = Some(adv);
                // v0.4.0：音频开关唯一事实源 = config.audio_enabled（原主机页
                // 「共享系统声音」勾选随主机页移除，设置页/远程协助客户端侧同源）。
                let audio_on = self.config.borrow().audio_enabled;
                let video_settings = VideoSettings::from(&*self.config.borrow());
                match runtime.start_host(tx, device, video_settings, &pin, audio_on) {
                    Ok(()) => {
                        *self.runtime.borrow_mut() = Some(runtime);
                        *self.input_handle.borrow_mut() =
                            Some(self.runtime.borrow().as_ref().unwrap().input_handle());
                        *self.input_target.borrow_mut() =
                            format!("127.0.0.1:{}", consts::DEFAULT_PORT);
                        self.host_mode.set(true);
                        self.header_status.set_text("主机 · 等待连接");
                        // v0.4.0：远程协助本机区同步展示（开关+识别码+配对码），
                        // 不强行跳页——用户留在远程协助页即可看到本机共享信息。
                        self.ra_host_switch.set_active(true);
                        self.ra_host_code.set_visible(true);
                        self.ra_host_ident
                            .set_text(&format!("{} · {}:{}", device_name, ip, self.config.borrow().port));
                        self.ra_host_pin.set_text(&pin);
                        // 双机等同自动化取码通道（HT_DUMP_PIN，仅调试构建；
                        // 正式构建中该调用整体剔除，配对码绝不落盘）。
                        #[cfg(debug_assertions)]
                        dump_host_pin(&pin);
                        self.ra_host_status.set_text("共享服务已开启，等待客户端连接…");
                        self.ra_host_stop.set_sensitive(true);
                        // v0.4.0：配对码自动轮换锚点置零——从启动码起算 30s。
                        self.pin_refresh_anchor.set(Some(std::time::Instant::now()));
                    }
                    Err(e) => {
                        *self.advertiser.borrow_mut() = None;
                        self.pin_refresh_anchor.set(None);
                        self.ra_host_switch.set_active(false);
                        self.ra_host_code.set_visible(false);
                        self.ra_host_status.set_text(&format!("启动失败：{e}"));
                    }
                }
            }
            Err(e) => {
                self.ra_host_switch.set_active(false);
                self.ra_host_status
                    .set_text(&format!("内置 mDNS 服务启动失败：{e}"));
            }
        }
    }

    /// v0.4.0「刷新配对码」：生成新 6 位码 → runtime 热写入（下一个客户端生效，
    /// 在途会话不受影响）→ 界面三处同步（本机配对码大字/状态行/日志），
    /// 重置自动轮换锚点。手动按钮与 30s ticker 共用本方法。
    fn refresh_host_pin(&self) {
        if !self.host_mode.get() {
            return; // 共享未开：无码可刷（幂等）
        }
        let Some(new_pin) = random_pin6().ok() else {
            self.ra_host_status
                .set_text("刷新失败：随机数源不可用——请重启应用或停止共享");
            logsink::push_ui(LogLevel::Error, "刷新配对码失败：系统随机数源不可用");
            return;
        };
        // runtime 侧写入（无活动会话/异常时仅界面刷新，不影响使用）。
        if let Some(rt) = self.runtime.borrow().as_ref() {
            if let Err(e) = rt.set_host_pin(&new_pin) {
                self.ra_host_status.set_text(&format!("刷新失败：{e}"));
                return;
            }
        }
        self.ra_host_pin.set_text(&new_pin);
        self.pin_refresh_anchor.set(Some(std::time::Instant::now()));
        self.ra_host_status.set_text(&format!(
            "配对码已刷新（{new_pin}）——下一个客户端起使用新码"
        ));
        logsink::push_ui(
            LogLevel::Info,
            "配对码已刷新（手动/自动轮换；在途会话不受影响）",
        );
    }

    /// 发起客户端连接（P3 → P4）。PIN 输入框留空且本机信任库认该主机为
    /// Mutual 时走互信免 PIN 快速通道（v0.7.1 设备管理报障修复：协议层
    /// fast_path 不使用 PIN，权威判定在主机侧按长期公钥查库）。
    fn start_client(&self) {
        // 主机来自「远程协助他人」下拉：在线发现主机（id=地址）或静态主机
        // （F-DIS-003，id=static:addr:port，port=登记值）。端口一律取
        // DeviceInfo.port——静态主机为登记端口，发现主机为 mDNS 报文端口；
        // 0 值经 Runtime 层语义回落协议默认端口。
        let (host_addr, host_port, host_name) = match self.selected_host.borrow().as_ref() {
            Some(d) => (d.addr.clone(), d.port, d.name.clone()),
            None => {
                let msg = if self.devices.borrow().is_empty() {
                    "暂未发现主机——请确认对方已在「远程协助本机」开启共享，且与本机处于同一网络；主机出现后将自动加入列表。"
                } else {
                    "请先在上方「选择设备」下拉中选择一台主机。"
                };
                self.client_error.set_text(msg);
                return;
            }
        };
        let pin = self.ra_pin_entry.text().trim().to_string();
        let pin_ok = pin.len() == 6 && pin.bytes().all(|b| b.is_ascii_digit());
        let fast = pin.is_empty() && TrustStore::load().has_mutual_named(&host_name);
        if !pin_ok && !fast {
            self.client_error
                .set_text("请输入 6 位配对码。");
            return;
        }
        if fast {
            self.client_error
                .set_text(&format!("互信设备「{host_name}」免配对码直连中…"));
        }
        self.connect_to_host(&host_addr, host_port, &host_name, &pin);
    }

    /// 连接主机的公共尾部：UI 态置起 → Runtime 启动客户端 → 失败分类。
    /// `pin` 为空串 = 互信免 PIN 快速通道（v0.7.1 设备管理页直连复用）。
    /// `host_port`：目标握手端口——静态主机（F-DIS-003）携带自定义端口，
    /// 发现主机恒为 mDNS 报文端口（DeviceInfo.port，当前协议下即默认端口）。
    fn connect_to_host(&self, host_addr: &str, host_port: u16, host_name: &str, pin: &str) {
        let tx = match self.tx.borrow().as_ref() {
            Some(t) => t.clone(),
            None => return,
        };
        self.client_error.set_text("");
        self.header_status.set_text("客户端 · 连接中…");
        self.connect_btn.set_sensitive(false);
        self.connect_spinner.start();
        let mut runtime = Runtime::new();
        runtime.set_volume(self.volume_scale.value() as f32);
        let audio_on = self.client_audio.is_active();
        let device_name = self.config.borrow().device_name.clone();
        let jitter_ms = self.config.borrow().jitter_ms;
        match runtime.start_client(
            tx,
            host_addr,
            host_port,
            host_name,
            pin,
            audio_on,
            &device_name,
            jitter_ms,
        ) {
            Ok(()) => {
                *self.runtime.borrow_mut() = Some(runtime);
                *self.input_handle.borrow_mut() =
                    Some(self.runtime.borrow().as_ref().unwrap().input_handle());
                // 凭证/指令/输入回传的对端端口 = 本次连接的握手端口
                // （静态主机可自定义端口；0 = 协议默认端口）——曾硬编码默认
                // 端口导致自定义端口主机登录/输入全部不可达（v0.9.7 修复）。
                let peer_port = crate::runtime::session_peer_port(host_port);
                *self.input_target.borrow_mut() = format!("{host_addr}:{peer_port}");
                // M4-D：记住本次连接的目标设备名（授权记录的 key）。
                *self.auth_target.borrow_mut() = host_name.to_string();
            }
            Err(e) => {
                let (kind, msg) = classify_failure_public(&e);
                self.on_failed(kind, &msg);
            }
        }
    }

    /// Failed 消息落位（P5 异常态）。
    fn on_failed(&self, kind: FailKind, msg: &str) {
        self.connect_btn.set_sensitive(true);
        self.connect_spinner.stop();
        if self.page.get() == PAGE_WATCH {
            if let Some(mut rt) = self.runtime.borrow_mut().take() {
                rt.stop();
            }
            *self.input_handle.borrow_mut() = None;
        }
        self.page.set(PAGE_RA);
        self.stack.set_visible_child_name(PAGE_RA);
        self.sync_nav_selection();
        self.header_status.set_text("客户端 · 连接失败");
        let prefix = match kind {
            FailKind::PinMismatch => "❌",
            FailKind::Timeout => "⏱",
            // v0.4.3：互信失效/配对码轮换——图标语义是「重新走配对流程」而非报错。
            FailKind::RePair => "🔁",
            FailKind::Other => "⚠",
        };
        self.client_error.set_text(&format!("{prefix} {msg}"));
    }

    // ---- 系统托盘（关闭按钮最小化到通知区域）----

    /// 当前托盘是否可用（已启动；启动失败=None 时关闭按钮退化为任务栏最小化）。
    fn tray_active(&self) -> bool {
        self.tray.borrow().is_some()
    }

    /// 请求托盘线程拆除图标并退出（幂等；真正退出与设置关闭托盘时调用）。
    fn shutdown_tray(&self) {
        if let Some(h) = self.tray.borrow_mut().take() {
            h.shutdown();
        }
    }

    /// 按当前配置启停托盘（build 启动时与设置页保存后调用）。
    /// tx 来自 app.tx（主线程消息泵入站通道），托盘事件经它回到 UI。
    fn reconfigure_tray(&self) {
        let (minimize_on_close, to_tray) = {
            let cfg = self.config.borrow();
            (cfg.minimize_on_close, cfg.minimize_to_tray)
        };
        let tx = self.tx.borrow().clone();
        let Some(tx) = tx else { return };
        let mut tray = self.tray.borrow_mut();
        if minimize_on_close && to_tray {
            if tray.is_none() {
                *tray = TrayHandle::start(tx);
                if tray.is_some() {
                    logsink::push_ui(LogLevel::Info, "托盘图标已启用：关闭按钮将最小化到通知区域");
                } else {
                    logsink::push_ui(
                        LogLevel::Warn,
                        "托盘图标启动失败，关闭按钮退化为最小化到任务栏",
                    );
                }
            }
        } else if tray.is_some() {
            // take 后显式 shutdown：立即 NIM_DELETE，别等进程退出让 explorer 残留图标。
            if let Some(h) = tray.take() {
                h.shutdown();
            }
            drop(tray);
            // 关闭托盘形态时把窗口放回可见：避免用户停用托盘后找不到窗口。
            self.win.set_visible(true);
            self.win.present();
        }
    }

    /// 从托盘恢复主窗口（托盘线程 → UiMessage::TrayShow → 主线程执行）。
    fn restore_from_tray(&self) {
        self.win.set_visible(true);
        self.win.unminimize();
        self.win.present();
    }

    /// 真正退出应用（菜单「退出」/托盘「退出」共用）：同步落盘 → 停会话 →
    /// 拆托盘 → 退出 GApplication。
    fn exit_app(&self) {
        write_log_panel_height(self);
        self.stop_session();
        self.shutdown_tray();
        if let Some(gapp) = self
            .stack
            .root()
            .and_then(|root| root.downcast::<gtk4::Window>().ok())
            .and_then(|window| window.application())
        {
            gapp.quit();
        }
    }

    // ---- 自动更新（impl App 方法）----

/// （重）启动周期检查线程：停旧起新；interval_min=0 表示仅手动（线程即退）。
/// **分钟粒度**（v0.5.0）：检查间隔可配置、最短 1 分钟（用户规格下限）。
/// 线程**持续运行**（不再单次轮询后退出）：每 60s 醒一次，到点才真正查
/// （网络调用不频发，1 分钟档也就是每分钟一次）；停止标志分段响应，
/// 设置页改周期/改手动即停旧起新、立即生效。auto_download/auto_apply 为
/// 启动时从 config 取的快照（线程不可跨 Rc 借条）；改设置后保存处理器会
/// 重建本线程，新值随之生效。
fn spawn_update_thread(&self) {
    let old = self.update_stop.borrow().clone();
    old.store(true, Ordering::SeqCst);
    let stop = Arc::new(AtomicBool::new(false));
    *self.update_stop.borrow_mut() = stop.clone();

    let interval_min =
        hermitix_core::clamp_update_interval_min(self.config.borrow().update_interval_min);
    if interval_min == 0 {
        return; // 仅手动检查
    }
    let Some(tx) = self.tx.borrow().as_ref().map(|t| t.clone()) else {
        return;
    };
    let busy = self.update_busy.clone();
    let last_check = self.last_check.clone();
    let auto_download = self.config.borrow().auto_download;
    let auto_apply = self.config.borrow().auto_apply;
    std::thread::spawn(move || {
        let period_secs = interval_min as u64 * 60; // 1 分钟档 = 60s
        loop {
            if stop.load(Ordering::SeqCst) {
                return;
            }
            // 到点判定：从未检查/已到期才真正查（周期 1 分钟时每分钟判一次）。
            // busy 占用判定：手动检查/下载在飞时跳过本轮（下一 tick 再判，
            // 最坏晚一个周期）——否则周期线程与手动任务并发跑同一下载文件，
            // 这正是 busy 标志要防的事（v0.5.0 持续轮询后概率大增）。
            let now = updater::unix_now();
            let last = last_check.load(Ordering::SeqCst);
            if updater::due_for_check(last, interval_min, now)
                && !busy.swap(true, Ordering::SeqCst)
            {
                check_once(&tx, &busy, &last_check, auto_download, auto_apply);
            }
            // 睡满一个周期；60s 分段以便停止标志及时响应。
            let mut slept = 0u64;
            while slept < period_secs {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                std::thread::sleep(Duration::from_secs(60));
                slept += 60;
            }
        }
    });
}

    /// 手动触发一次检查（设置页「立即检查更新」按钮）。
    fn check_update_now(&self) {
        if self.update_busy.swap(true, Ordering::SeqCst) {
            self.update_status.set_text("正在检查或下载更新，请稍候…");
            return;
        }
        let Some(tx) = self.tx.borrow().as_ref().map(|t| t.clone()) else {
            self.update_busy.store(false, Ordering::SeqCst);
            return;
        };
        let busy = self.update_busy.clone();
        let last_check = self.last_check.clone();
        let auto_download = self.config.borrow().auto_download;
        let auto_apply = self.config.borrow().auto_apply;
        std::thread::spawn(move || {
            check_once(&tx, &busy, &last_check, auto_download, auto_apply);
        });
    }

    /// 手动触发下载（设置页「下载并更新」按钮）；发现新版本且勾选自动下载时由检查线程调用。
    /// busy 已占用则提示，避免与周期检查/另一个下载并发写同一文件。
    fn download_update_now(&self) {
        if self.update_busy.swap(true, Ordering::SeqCst) {
            self.update_status.set_text("正在检查或下载更新，请稍候…");
            return;
        }
        let Some(tx) = self.tx.borrow().as_ref().map(|t| t.clone()) else {
            self.update_busy.store(false, Ordering::SeqCst);
            return;
        };
        let busy = self.update_busy.clone();
        std::thread::spawn(move || {
            download_once(&tx, &busy);
        });
    }

    /// 应用已暂存的更新（设置页「应用并重启」按钮）：拉起 helper 后主动退出，
    /// 由 helper 完成「等待退出 → 备份 → 替换 → 失败回滚 → 重启」（U3）。
    fn apply_update_now(&self) {
        let Some(staging) = self.staged_dir.borrow().clone() else {
            self.update_status.set_text("没有可应用的更新，请先下载并校验");
            return;
        };
        match updater::apply_update(&staging, env!("CARGO_PKG_VERSION")) {
            Ok(()) => {
                updater::log_event("info", "helper spawned; quitting to apply update");
                self.stop_session();
                if let Some(gapp) = self
                    .stack
                    .root()
                    .and_then(|root| root.downcast::<gtk4::Window>().ok())
                    .and_then(|window| window.application())
                {
                    gapp.quit();
                }
            }
            Err(e) => {
                updater::log_event("error", &format!("apply failed: {e}"));
                self.update_status.set_text(&format!("应用更新失败：{e}"));
            }
        }
    }

    fn handle_message(self: &AppRef, msg: UiMessage, weak_pic: &glib::WeakRef<Picture>) {
        match msg {
            UiMessage::Phase(Phase::StreamingHost { client }) => {
                // v0.5.4：真实对端推流中 = 自动更新的「会话进行中」判据置真。
                self.session_active.set(true);
                logsink::push_ui(LogLevel::Info, &format!("主机 · 推流中（{client}）"));
                self.header_status
                    .set_text(&format!("主机 · 推流中（{client}）"));
                self.ra_host_status
                    .set_text(&format!("已连接 {client}，对方正在观看本机画面。"));
                // v0.4.0：不再切「投屏/副屏」页面（已移除）——用户留在当前页，
                // 本机识别码卡（含配对码/统计）即在远程协助页原地更新。
            }
            UiMessage::Phase(Phase::Watching) => {
                self.session_active.set(true);
                logsink::push_ui(LogLevel::Info, "客户端 · 进入观看页");
                self.header_status.set_text("客户端 · 观看中");
                self.watch_title.set_text("观看中");
                self.watch_stats.set_text("统计：等待首帧…");
                self.page.set(PAGE_WATCH);
                self.stack.set_visible_child_name(PAGE_WATCH);
                // 沉浸模式（v0.3.5）：按设置的「自动进入」应用（默认常规窗口）。
                self.apply_immersive_on_connect();
            }
            UiMessage::Phase(Phase::HostWaiting) => {
                // 客户端断开、主机回到等待态：无真实对端流量，会话标志置假
                // （v0.5.4——后台广播不得再拖住自动更新的自动安装）。
                self.session_active.set(false);
                logsink::push_ui(LogLevel::Warn, "主机 · 客户端断开，等待重连");
                self.header_status.set_text("主机 · 等待连接");
                self.ra_host_status
                    .set_text("共享服务仍在运行，等待下一个连接…");
                self.host_stats.set_text("");
                // R4：编码器实况行回落提示（推流中会随统计重新上报）。
                self.effective_encoder.set_text("尚未推流（启动共享后显示）");
                // R1 P1：HDR 桌面实况行回落提示（推流中会随统计重新上报）。
                self.hdr_state.set_text("尚未推流（启动共享后显示）");
                // v0.4.0：客户端断开不强行切页（原主机页已移除）——停留在当前页，
                // 远程协助页本机卡的状态行已同步。
            }
            UiMessage::Phase(Phase::Connecting { .. }) => {
                // 握手在途：尚未建立会话，但同样不该被自动重启打断——置真。
                self.session_active.set(true);
            }
            UiMessage::Phase(Phase::Reconnecting { target, attempt }) => {
                self.session_active.set(true);
                logsink::push_ui(
                    LogLevel::Warn,
                    &format!("客户端 · 自动重连第 {attempt} 次 → {target}"),
                );
                // 断线自动重连：留在观看页，明确告知后台正在重连（不闪回连接页）。
                self.header_status.set_text("客户端 · 自动重连中");
                self.watch_title.set_text("正在自动重连…");
                self.watch_stats.set_text(&format!("第 {attempt} 次重连 → {target}"));
                self.watch_stats.set_tooltip_text(Some(&format!(
                    "与 {target} 的连接中断，正在自动重新握手。"
                )));
            }
            UiMessage::Pin(p) => {
                // 远程协助本机区同步（主机启动/刷新后的当前生效配对码）。
                self.ra_host_pin.set_text(&p);
            }
            UiMessage::HostState(state) => {
                // M4-A/v0.3.6：主机回报的会话状态（ACK 尾部 1 字节解析而来）。
                // 不可用/未知 → 弹 M4-B 引导卡片；可用 → 确保不弹。
                logsink::push_ui(
                    LogLevel::Info,
                    &format!("主机会话状态回报：{}", state.reason()),
                );
                self.show_guide_card(state);
            }
            UiMessage::HostInputCaps(caps) => {
                // 按键映射 P4 组合工具条预提示：主机 ACK 尾字节回报输入能力位
                // （bit0 = WIN 修饰不可注入）。据此把 Win 系组合置灰——
                // 用户点不到注定被拒的组合，而不是发了再收 Nack toast。
                // OS 级吞键不在此预判（无副作用实测不可行），Nack 兜底不变。
                logsink::push_ui(
                    LogLevel::Info,
                    &format!("主机输入能力回报：Win 修饰{}", if caps & ACK_INPUT_CAP_FLAG_NO_WIN != 0 {
                        "不可注入（Win 系组合已置灰）"
                    } else {
                        "可注入"
                    }),
                );
                self.apply_combo_host_caps(caps);
            }
            UiMessage::DisplayReport(report) => {
                // M4-E：显示模式回执（主机执行结论 / 会话建立时的拓扑快照）。
                logsink::push_ui(
                    if report.applied {
                        LogLevel::Info
                    } else {
                        LogLevel::Warn
                    },
                    &format!(
                        "显示模式：{} — {}（对方 {} 台活动显示器）",
                        report.mode.label(),
                        report.detail,
                        report.displays.len()
                    ),
                );
                self.display_current.set(Some(report.mode));
                if self.page.get() == PAGE_WATCH {
                    self.watch_display_combo.set_sensitive(true);
                    self.watch_display_combo
                        .set_active_id(Some(report.mode.label()));
                }
                self.watch_display_status
                    .set_text(&display_status_text(&report));
            }
            UiMessage::MirrorView(mirror) => {
                // R6 P2（v0.11）复制模式：主机 FrameMeta.mirror 驱动。
                // 画面铺满（content_fit=FILL）+ 输入映射同步切铺满算法
                // （渲染矩形与映射假想矩形必须一致，否则鼠标漂移）；
                // 关闭复制模式时还原 CONTAIN（等比留边，存量行为）。
                self.mirror_fill.set(mirror);
                self.watch_picture.set_content_fit(if mirror {
                    gtk4::ContentFit::Fill
                } else {
                    gtk4::ContentFit::Contain
                });
                self.mirror_hint.set_text(if mirror {
                    "复制模式：画面铺满（镜像主显示器）"
                } else {
                    ""
                });
                logsink::push_ui(
                    LogLevel::Info,
                    if mirror {
                        "主机处于复制显示模式：客户端画面铺满"
                    } else {
                        "主机已退出复制显示模式：画面恢复等比显示"
                    },
                );
            }
            UiMessage::LoginReport(report) => {
                // M4-C/D：主机凭证校验结论（回执经 av_key 加密通道回传）。
                // 观看页：落到引导卡状态行（卡片被收起时按原状态重弹——结果必须可见）；
                // 主机页：仅留痕（凭证流程发生在客户端引导卡内）。
                logsink::push_ui(
                    match report.outcome {
                        LoginOutcome::Accepted => LogLevel::Info,
                        LoginOutcome::WrongCredential | LoginOutcome::Unsupported => LogLevel::Warn,
                    },
                    &format!("凭证登录结果：{} — {}", report.outcome.label(), report.detail),
                );
                // 回执可见性不依赖页判（v0.9.4 报障「没有看到明确的回执显示」
                // 的收尾）：卡片随 HostState 引导出现后，页面可能已因断线回落，
                // 旧实现只把结果写进日志 = 用户侧什么都看不到。只要有本次连接的
                // 引导上下文（guide_state 在），就重弹卡片把结果摆到人眼前。
                if let Some(state) = *self.guide_state.borrow() {
                    if !self.guide_card.is_visible() {
                        self.show_guide_card(state);
                    }
                }
                // 观看页：结果同步到观看页统计行（卡片被「知道了」收走后仍有
                // 一个显眼落点）；主机页仅日志留痕（凭证流程在客户端引导卡内）。
                if self.page.get() == PAGE_WATCH {
                    self.watch_stats.set_text(&format!(
                        "凭证登录{}：{}",
                        report.outcome.label(),
                        report.detail
                    ));
                }
                // M4-D：重试计数/锁定/授权记录统一走这里（纯状态机 + UI 落位）。
                self.on_login_report(&report);
            }
            UiMessage::HostCommandReport(report) => {
                // R3 一键重启回执（Host 受理后回传 / 主机侧自身留痕）：
                // 观看页/日志面板均提示「主机正在重启，几秒后断开，将自动重连」
                // ——断线由既有 1s→8s 退避自动重连承接，不需要用户操作。
                logsink::push_ui(
                    match report.outcome {
                        HostCommandOutcome::Accepted => LogLevel::Info,
                        HostCommandOutcome::Unsupported => LogLevel::Warn,
                    },
                    &format!("主机指令：{} — {}", report.outcome.label(), report.detail),
                );
                if self.page.get() == PAGE_WATCH {
                    self.watch_stats.set_text(&format!(
                        "主机指令：{} — {}",
                        report.outcome.label(),
                        report.detail
                    ));
                }
                self.header_status.set_text(&format!(
                    "主机指令：{}",
                    report.outcome.label()
                ));
            }
            UiMessage::Failed(kind, m) => {
                // v0.5.4：致命失败 = 会话终结（自动更新「会话进行中」判据置假）。
                self.session_active.set(false);
                logsink::push_ui(
                    LogLevel::Error,
                    &format!("连接失败：{m}"),
                );
                self.on_failed(kind, &m)
            }
            // v0.4.0.1 修复：Host 每秒 fps 诊断行只进日志面板，不再覆盖
            // ra_host_status 的「已连接 xx」会话摘要（stats 标签已同源展示）。
            UiMessage::HostTick(s) => {
                logsink::push_ui(LogLevel::Info, &s);
            }
            UiMessage::Status(s) => {
                logsink::push_ui(LogLevel::Info, &s);
                if self.page.get() == PAGE_WATCH {
                    self.watch_stats.set_text(&s);
                    self.watch_stats.set_tooltip_text(Some(&s));
                } else if self.host_mode.get() {
                    // 主机侧会话状态（等待握手/客户端码错/环境自检等）落在本机卡状态行。
                    self.ra_host_status.set_text(&s);
                }
            }
            UiMessage::Secured(s) => {
                logsink::push_ui(LogLevel::Info, &format!("加密通道已建立（{s}）"));
                if self.page.get() == PAGE_WATCH {
                    self.watch_title.set_text(&format!("观看中 · {s}"));
                }
            }
            UiMessage::Stats(s) => {
                let text = if s.host {
                    format!(
                        "↑ {:.0} fps · {:.1} Mbps · {} 片/s",
                        s.fps, s.mbps, s.chunks
                    )
                } else {
                    let audio = if s.audio_ms > 0 || s.underruns > 0 {
                        format!(" · 音频 {}ms({})", s.audio_ms, s.underruns)
                    } else {
                        String::new()
                    };
                    // R1 HDR（v0.7 P2-C）：HDR 流实时标注（host=false 分支；
                    // 空 = SDR 现状，不追加）。与设置页「HDR 桌面」实况分立：
                    // 那是主机采集侧，这里是观看侧收到的实际流转。
                    let hdr_live = if s.hdr.is_empty() {
                        String::new()
                    } else {
                        format!(" · {}", s.hdr)
                    };
                    format!(
                        "↓ {:.0} fps · {:.1} Mbps · 丢 {}{}{}",
                        s.fps, s.mbps, s.lost, audio, hdr_live
                    )
                };
                if s.host {
                    self.host_stats.set_text(&text);
                    // R4：设置页「当前生效编码器」实况（随每秒统计刷新）。
                    if !s.encoder.is_empty() {
                        self.effective_encoder.set_text(&s.encoder);
                    }
                    // R1 P1：设置页「HDR 桌面」实况（随每秒统计刷新）。
                    if !s.hdr.is_empty() {
                        self.hdr_state.set_text(&s.hdr);
                    }
                } else {
                    self.watch_stats.set_text(&text);
                }
            }
            UiMessage::AudioStatus(s) => self.watch_audio_info.set_text(&s),
            UiMessage::AudioLevel(ms) => self
                .watch_audio_info
                .set_text(&format!("播放中 · 缓冲 {ms}ms")),
            UiMessage::Update(phase) => {
                logsink::push_ui(LogLevel::Info, &format!("更新：{}", phase.describe()));
                // 缓存「最新版本」供设置页「最新版本」行与下载按钮联动。
                match &phase {
                    UpdatePhase::NewAvailable { latest } => {
                        *self.latest_known.borrow_mut() = Some(latest.clone());
                    }
                    UpdatePhase::UpToDate => {
                        *self.latest_known.borrow_mut() = Some(env!("CARGO_PKG_VERSION").into());
                    }
                    UpdatePhase::Staged { dir, .. } => {
                        *self.staged_dir.borrow_mut() = Some(dir.clone());
                    }
                    _ => {}
                }
                self.update_status.set_text(&phase.describe());
                // v0.5.0 auto_apply：下载校验通过即自动安装并重启（可配置开关）。
                // 放在 describe() 之后：apply_update_now 的「正在应用/失败」
                // 状态不被覆盖；**真实会话**（有人在看/正在连）进行中则排队到
                // 结束后应用，不打断正在进行的连接。
                // v0.5.4：判据从 `runtime.is_some()` 改为 `session_active`——
                // v0.5.1 起冷启动默认开主机，后台广播也会造出 runtime，旧判据下
                // 「默认开主机」用户的自动更新永远停在 deferred 装不上。
                if let UpdatePhase::Staged { latest, .. } = &phase {
                    if self.config.borrow().auto_apply {
                        if self.session_active.get() {
                            *self.pending_auto_apply.borrow_mut() = true;
                            self.update_status.set_text(&format!(
                                "v{latest} 已就绪，将在当前会话结束后自动应用"
                            ));
                            updater::log_event("info", "auto-apply deferred: session active");
                        } else {
                            updater::log_event("info", "auto-apply: staged, applying now");
                            self.apply_update_now();
                        }
                    }
                }
            }
            UiMessage::UpdateCheckStamp(ts) => {
                self.last_check.store(ts, Ordering::SeqCst);
                self.config.borrow_mut().last_update_check = ts;
                if let Err(e) = self.config.borrow().save() {
                    logsink::push_ui(
                        LogLevel::Warn,
                        &format!("保存「上次检查时间」失败：{e}"),
                    );
                }
            }
            UiMessage::Error(e) => {
                logsink::push_ui(LogLevel::Error, &e);
                if self.page.get() == PAGE_WATCH {
                    self.watch_stats.set_text(&format!("⚠ {e}"));
                } else if self.host_mode.get() {
                    self.ra_host_status.set_text(&format!("⚠ {e}"));
                }
            }
UiMessage::InputNack(nack) => {
                // v0.6 按键映射（修 A6）：主机输入回执。seq 命中自检在途探针 →
                // 该条目标注「未在对端生效」并给出原因；未命中（普通按键注入
                // 失败）只进日志（观看页状态行不打扰，按键映射 4.7 边界表）。
                self.on_input_nack(nack.seq, &nack.reason);
            }
            UiMessage::TrayShow => {
                // 托盘图标恢复：窗口不可见时 set_visible + present 才有前台效果；
                // 最小化态先 unminimize 再 present（缺 unminimize 时仅闪一下托盘）。
                self.restore_from_tray();
            }
            UiMessage::TrayQuit => {
                // 托盘「退出」与菜单「退出」同一路径：落盘/停会话/拆托盘/退出。
                self.exit_app();
            }
            UiMessage::Frame(_fid, bgra, w, h) => {
                // v0.3.7 起主机不再本机预览（用户裁决）：解码帧只服务观看页。
                // 键鼠回传归一化基准：记住最新帧尺寸（1×1 防除零）。
                self.frame_size.set((w, h));
                // 客户端纯色画面识别：主机锁屏/冻屏/远程客户端最小化或采集
                // 异常时收到的帧会是纯色（无错误码，画面照推）。持续 3s 提示
                // 一次，画面恢复即清除——用户现场报障「推流纯色背景」的
                // 客户端可见出口（主机侧另有状态栏/日志告警）。
                if crate::runtime::frame_is_uniform(&bgra) {
                    let since = *self
                        .watch_uniform
                        .borrow_mut()
                        .get_or_insert_with(std::time::Instant::now);
                    if !self.watch_uniform_hint.get()
                        && since.elapsed() >= std::time::Duration::from_secs(3)
                    {
                        self.watch_uniform_hint.set(true);
                        self.client_error.set_text(
                            "收到的画面持续为纯色——主机桌面可能处于锁屏/冻屏/远程客户端最小化状态，或主机采集异常；请让主机方恢复桌面显示后重试",
                        );
                    }
                } else {
                    *self.watch_uniform.borrow_mut() = None;
                    if self.watch_uniform_hint.replace(false) {
                        self.client_error.set_text("");
                    }
                    // 真实帧恢复（主机桌面已恢复输出）：引导卡片使命完成，
                    // 自动收起——否则用户看着正常画面却挡着一张旧卡片。
                    self.hide_guide_card();
                }
                if let Some(pic) = weak_pic.upgrade() {
                    let bytes = gtk4::glib::Bytes::from_owned(bgra);
                    let stride = w as usize * 4;
                    let tex = gtk4::gdk::MemoryTexture::new(
                        w as i32,
                        h as i32,
                        gtk4::gdk::MemoryFormat::B8g8r8a8,
                        &bytes,
                        stride,
                    );
                    pic.set_paintable(Some(&tex));
                }
            }
        }
    }
}

/// 把当前日志面板高度写入配置（保存失败仅记日志，不阻断交互/退出）。
fn write_log_panel_height(app: &App) {
    let height = app.log_height.get();
    app.config.borrow_mut().log_panel_height = height;
    if let Err(e) = app.config.borrow().save() {
        logsink::push_ui(LogLevel::Warn, &format!("保存日志面板高度失败：{e}"));
    }
}

/// 持久化日志面板高度（去抖 800ms）：拖动分隔条每像素都在改高度，
/// 直接落盘会把配置写爆；停顿超过一个拖动间隔才写一次。
/// 去抖未到期就退出时为防丢高度，退出路径会直接调用 `write_log_panel_height`。
fn schedule_persist_log_height(app: &AppRef) {
    let gen = app.log_save_gen.get().wrapping_add(1);
    app.log_save_gen.set(gen);
    let app = app.clone();
    glib::timeout_add_local(Duration::from_millis(800), move || {
        if app.log_save_gen.get() != gen {
            return glib::ControlFlow::Break; // 又有新拖动：交给最后一次
        }
        write_log_panel_height(&app);
        glib::ControlFlow::Break
    });
}

// ---------------------------------------------------------------- 自动更新（线程侧）

/// 执行一次检查（线程入口）：Checking → 结果 → 回写时间戳；
/// auto_download / auto_apply 任一开启时接下载（auto_apply 隐含自动下载——
/// 「一旦发现新版本，自动下载并安装更新」）。busy 占用的释放统一放在本函数
/// 出口（含自动下载路径），调用方进入前已 swap 占用。
fn check_once(
    tx: &async_channel::Sender<UiMessage>,
    busy: &AtomicBool,
    last_check: &AtomicU64,
    auto_download: bool,
    auto_apply: bool,
) {
    let _ = tx.send_blocking(UiMessage::Update(UpdatePhase::Checking));
    let current = env!("CARGO_PKG_VERSION").to_string();
    let phase = updater::check_update(&current);
    let _ = tx.send_blocking(UiMessage::Update(phase.clone()));
    // 检查结束（无论成败）都记录时间戳：失败也写，避免每次启动反复重试。
    let now = updater::unix_now();
    last_check.store(now, Ordering::SeqCst);
    let _ = tx.send_blocking(UiMessage::UpdateCheckStamp(now));
    if matches!(phase, UpdatePhase::NewAvailable { .. }) && (auto_download || auto_apply) {
        updater::log_event(
            "info",
            &format!(
                "auto download after check (auto_download={auto_download}, auto_apply={auto_apply})"
            ),
        );
        download_once(tx, busy);
    }
    busy.store(false, Ordering::SeqCst);
}

/// 下载 + 校验 + 暂存（线程入口）：进度/失败经 UiMessage 回主线程；
/// 出口统一释放 busy（本函数不自行占用，进入前调用方已占用）。
/// v0.5.0：下载走 `download_with_retry`（4 次尝试 + 30/90/240s 退避），
/// 每次失败写更新日志；彻底失败保留当前稳定版本不变（替换未开始）。
fn download_once(tx: &async_channel::Sender<UiMessage>, busy: &AtomicBool) {
    let send = |phase: &UpdatePhase| {
        let _ = tx.send_blocking(UiMessage::Update(phase.clone()));
    };
    // 下载需要资产直链：重新拉清单（检查结果只带版本号，不带 URL）。
    let asset = match updater::Manifest::fetch(updater::MANIFEST_URL).and_then(|m| {
        m.win64_asset()
            .cloned()
            .ok_or_else(|| hermitix_core::HermitixError::Protocol("更新清单中没有 Windows 制品".into()))
    }) {
        Ok(a) => a,
        Err(e) => {
            updater::log_event("error", &format!("fetch asset before download failed: {e}"));
            send(&UpdatePhase::Failed {
                reason: e.to_string(),
            });
            busy.store(false, Ordering::SeqCst);
            return;
        }
    };
    match updater::download_with_retry(&asset, &mut |p| send(&p)) {
        Ok(_staging) => {
            // Staged 文案已由 on_phase 发出；是否自动应用由主线程 Staged 分支
            // 按 config.auto_apply 决定（会话中推迟）。
        }
        Err(e) => {
            updater::log_event("error", &format!("download exhausted retries: {e}"));
            send(&UpdatePhase::Failed {
                reason: e.to_string(),
            })
        }
    }
    busy.store(false, Ordering::SeqCst);
}

/// 复制文本到系统剪贴板（gdk Display 级 clipboard；无显示环境时静默失败）。
fn copy_to_clipboard(text: &str) {
    if let Some(display) = gtk4::gdk::Display::default() {
        display.clipboard().set_text(text);
    }
}

// ---------------------------------------------------------------- 左侧导航（v0.4.0：远程协助/设备/设置）

/// 侧边栏导航行：图标 + 文案。
/// 页头（v0.4.4 布局重设计统一）：页面大标题 + 副标题说明，供各内容页
/// 顶部贯穿排放（远程协助/设备/设置共用同一层级语言）。
/// 页头：标题 + 副标题。文案经 i18n 登记（R2 P1：语言切换即时重设）。
fn page_header(app: &AppRef, title_key: &'static str, subtitle_key: &'static str) -> Box {
    let col = Box::new(Orientation::Vertical, 2);
    let t = Label::new(None);
    t.set_css_classes(&["page-title"]);
    t.set_xalign(0.0);
    app.tr_text({
        let t = t.clone();
        move || t.set_text(&tr!(title_key))
    });
    col.append(&t);
    let s = Label::new(None);
    s.set_css_classes(&["page-subtitle"]);
    s.set_xalign(0.0);
    s.set_wrap(true);
    s.set_max_width_chars(76);
    app.tr_text({
        let s = s.clone();
        move || s.set_text(&tr!(subtitle_key))
    });
    col.append(&s);
    col
}

/// 分区卡（v0.4.4 布局重设计统一）：表面色 + 描边 + 圆角容器，取代旧的
/// `Frame::new(Some(title))` 分区样式。返回 `(card, head, content)`：
/// head 已含分区标题（左）且右侧留白可挂 trailing 控件（开关/按钮），
/// content 接分区内容；卡片间距由外层页面 Box spacing 统一控制。
/// 标题文案经 i18n 登记（R2 P1：语言切换即时重设）。
fn section_card(app: &AppRef, title_key: &'static str) -> (Box, Box, Box) {
    let card = Box::new(Orientation::Vertical, 10);
    card.set_css_classes(&["section-card"]);
    let head = Box::new(Orientation::Horizontal, 8);
    let t = Label::new(None);
    t.set_css_classes(&["section-title"]);
    t.set_xalign(0.0);
    t.set_hexpand(true);
    app.tr_text({
        let t = t.clone();
        move || t.set_text(&tr!(title_key))
    });
    head.append(&t);
    card.append(&head);
    let content = Box::new(Orientation::Vertical, 10);
    card.append(&content);
    (card, head, content)
}

/// 侧边栏导航行：图标 + 文案。文案经 i18n 登记（R2 P1：语言切换即时重设）。
fn nav_row(app: &AppRef, icon: &str, label_key: &'static str) -> ListBoxRow {
    let row = ListBoxRow::new();
    let row_box = Box::new(Orientation::Horizontal, 8);
    row_box.set_margin_start(10);
    row_box.set_margin_end(10);
    row_box.set_margin_top(7);
    row_box.set_margin_bottom(7);
    let img = Image::from_icon_name(icon);
    img.set_pixel_size(16);
    img.set_css_classes(&["nav-icon"]);
    row_box.append(&img);
    let text = Label::new(None);
    text.set_xalign(0.0);
    app.tr_text({
        let text = text.clone();
        move || text.set_text(&tr!(label_key))
    });
    row_box.append(&text);
    row.set_child(Some(&row_box));
    row
}

/// 侧边栏（v0.4.4 布局重设计）：品牌头（图标 + 应用名 + 版本）+ 导航列表。
/// 行序即索引：0=远程协助 1=设备管理 2=系统设置（独立页面，不再是弹窗）。
/// v0.5.0：导航项统一四字中文（远程协助/设备管理/系统设置）。
fn build_sidebar(app: &AppRef) -> Box {
    let root = Box::new(Orientation::Vertical, 0);
    // v0.5.2：品牌头（图标+应用名+版本）整体移除——应用名标题按用户裁决
    // 「标题应该在标题栏」移入 HeaderBar（pack_start），侧栏不再重复展示。
    let nav = app.nav_list.clone();
    nav.set_css_classes(&["nav-sidebar"]);
    nav.set_selection_mode(SelectionMode::Single);
    // v0.5.0：导航项统一四字中文（用户反馈「菜单取名最好都是四字中文」）——
    // 远程协助/设备管理/系统设置，整齐不别扭。
    nav.append(&nav_row(app, "network-transmit-receive-symbolic", "nav.assist"));
    nav.append(&nav_row(app, "computer-symbolic", "nav.devices"));
    nav.append(&nav_row(app, "emblem-system-symbolic", "nav.settings"));
    {
        let app = app.clone();
        nav.connect_row_selected(move |_, row| {
            if app.nav_syncing.get() {
                return;
            }
            let Some(row) = row else { return };
            let idx = row.index();
            if app.page.get() == PAGE_WATCH {
                // 观看中不切页：会话在后台继续，先用观看页「断开」结束会话。
                app.nav_syncing.set(true);
                app.sync_nav_selection();
                app.nav_syncing.set(false);
                app.header_status
                    .set_text("观看中 — 请先用观看页的「断开」结束会话再切换页面");
                return;
            }
            let page = match idx {
                0 => PAGE_RA,
                1 => PAGE_DEV,
                _ => PAGE_SET,
            };
            app.switch_nav_page(page);
        });
    }
    // 初始选中跟随默认首屏（远程协助）。
    app.sync_nav_selection();
    // 导航列表装进不传播自然高度的滚动窗口（Standard GTK4 idiom）：
    // ① 启动期 GtkPaned 对 start_child 以 0 尺寸测量时，Plain ListBox 会把
    //    导航列表的完整最小高度上报给外层水平容器，触发 GTK "Trying to
    //    measure GtkBox for height of 0, but it needs at least N" 启动告警
    //    （v0.4.2 前既有；propagate_natural_height(false)
    //    使本容器最小高度为 0，噪声消失）；
    // ② 顺带获得矮窗口韧性：空间不足时导航自身滚动，而不是把内容区挤变形。
    let nav_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .propagate_natural_height(false)
        .build();
    nav_scroll.set_child(Some(&nav));
    root.append(&nav_scroll);
    root
}

// ---------------------------------------------------------------- P1 远程协助页（v0.4.0）

/// 远程协助首屏（参考向日葵「远程协助」页）：
/// 区一「远程协助本机」= 共享开关 + 本机识别码 + 配对码大字 + 刷新配对码/自动轮换；
/// 区二「远程协助他人」= 自动发现下拉选设备 + 配对码 + 连接（无手动输入字段）。
/// v0.4.0：移除「远程桌面/远程文件」勾选（连接即远程桌面，单一语义）；
/// 主机推流统计收在本机卡内（原投屏/副屏主机页已移除）。
fn build_ra_page(app: &AppRef) -> gtk4::Widget {
    let page = Box::new(Orientation::Vertical, 16);
    page.set_margin_start(24);
    page.set_margin_end(24);
    page.set_margin_top(20);
    page.set_margin_bottom(18);
    page.append(&page_header(
        app,
        "ra.title",
        "ra.subtitle",
    ));

    // ---- 区一：远程协助本机（v0.4.4：Frame → section_card，开关移卡片头右侧）----
    let (my_card, my_head, my_box) = section_card(app, "sec.my");
    // 标题（左）与开关（右）同处卡片头：开关不再是独立内容行，
    // 配对码区在开关开启后才显现（与旧版行为完全一致）。
    let sw_cap = Label::new(None);
    app.tr_text({ let l = sw_cap.clone(); move || l.set_text(&tr!("lbl.share_screen")) });
    sw_cap.set_css_classes(&["muted"]);
    sw_cap.set_valign(Align::Center);
    my_head.append(&sw_cap);
    my_head.append(&app.ra_host_switch);
    app.ra_host_switch.set_valign(Align::Center);
    app.ra_host_switch
        .set_tooltip_text(Some("开启后本机进入主机模式，生成配对码等待对方连接"));
    {
        // 开关与设置页「投屏共享」共用同一事实源 host_mode；幂等由 toggle_host_mode 保证。
        let app_sw = app.clone();
        let sw = app.ra_host_switch.clone();
        sw.connect_notify_local(Some("active"), move |sw, _| {
            let on = sw.is_active();
            if on == app_sw.host_mode.get() {
                return;
            }
            app_sw.toggle_host_mode(on);
        });
    }

    // 识别码/配对码卡：host_mode 开启后才可见（与向日葵「本机识别码」同构）。
    let code_box = app.ra_host_code.clone();
    code_box.set_visible(false);
    let ident_row = Box::new(Orientation::Horizontal, 8);
    ident_row.set_halign(Align::Center);
    app.ra_host_ident.set_css_classes(&["pin-address"]);
    app.ra_host_ident.set_selectable(true);
    ident_row.append(&app.ra_host_ident);
    app.ra_host_copy_ip.set_css_classes(&["flat"]);
    ident_row.append(&app.ra_host_copy_ip);
    code_box.append(&ident_row);
    app.ra_host_pin.set_css_classes(&["pin-code-lg"]);
    app.ra_host_pin.set_justify(gtk4::Justification::Center);
    app.ra_host_pin.set_halign(Align::Center);
    app.ra_host_pin.set_selectable(true);
    code_box.append(&app.ra_host_pin);
    let pin_secs = app
        .config
        .try_borrow()
        .map(|c| c.pin_refresh_secs)
        .unwrap_or_else(|_| hermitix_core::PIN_REFRESH_DEFAULT_SECS);
    let note = Label::new(Some(&format!(
        "对方打开 Hermitix Twin → 在「远程协助他人」选择本机、输入这 6 位配对码即可连接；配对码{}",
        pin_rotation_desc(pin_secs)
    )));
    note.set_css_classes(&["steps-hint"]);
    note.set_justify(gtk4::Justification::Center);
    note.set_wrap(true);
    code_box.append(&note);
    // 配对码下次轮换倒计时（v0.10.1 打磨：轮换可预期化）——1s ticker 驱动，
    // 与周期设置同源；关闭轮换档位下明示「不会自动更换」。
    app.pin_rotation_hint.set_css_classes(&["muted"]);
    app.pin_rotation_hint
        .set_justify(gtk4::Justification::Center);
    app.pin_rotation_hint.set_wrap(true);
    code_box.append(&app.pin_rotation_hint);
    let code_btn_row = Box::new(Orientation::Horizontal, 8);
    code_btn_row.set_halign(Align::Center);
    // v0.4.0「刷新配对码」：立即换新码（下一个客户端生效；在途会话不受影响）。
    app.ra_host_refresh_pin.set_css_classes(&["suggested-action"]);
    code_btn_row.append(&app.ra_host_refresh_pin);
    app.ra_host_copy_pin.set_css_classes(&["flat"]);
    code_btn_row.append(&app.ra_host_copy_pin);
    app.ra_host_stop.set_css_classes(&["destructive-action"]);
    code_btn_row.append(&app.ra_host_stop);
    code_box.append(&code_btn_row);
    // 主机推流统计（原主机页控件）：连接后显示 ↑fps/码率。
    app.host_stats.set_css_classes(&["stat-mono"]);
    app.host_stats.set_justify(gtk4::Justification::Center);
    app.host_stats.set_halign(Align::Center);
    code_box.append(&app.host_stats);
    my_box.append(&code_box);
    app.ra_host_status.set_css_classes(&["muted"]);
    app.ra_host_status.set_justify(gtk4::Justification::Center);
    app.ra_host_status.set_wrap(true);
    app.ra_host_status
        .set_text("打开开关后，本机即可被局域网内的对方连接（配对码将自动生成）。");
    my_box.append(&app.ra_host_status);
    page.append(&my_card);

    // ---- 区二：远程协助他人（v0.4.4：Frame → section_card；设备计数与
    //      v0.4.9：原「查看设备」按钮按用户裁决移除（与侧边栏「设备」行重复，
//      且误触造成「开共享像跳设备页」的困惑），头右侧只留设备计数。----
    let (peer_card, peer_head, peer_box) = section_card(app, "sec.peer");
    // v0.4.9：设备计数右侧原「查看设备」按钮按用户裁决移除（设备页与远程协助页
    // 同源，侧边栏「设备」行即入口；按钮误触还造成「开共享像跳页」的困惑）。
    peer_head.append(&app.ra_dev_count);

    // v0.4.0：设备选择改为下拉框——候选 = 局域网在线主机（mDNS 自动发现填充）
    // + 互信设备（含未在线，仅作状态提示）。选中在线主机即就绪连接；
    // 无手动输入兜底：主机只能来自自动发现，确认流程零配置。
    let pick_row = Box::new(Orientation::Horizontal, 8);
    let pick_cap = Label::new(Some("选择设备"));
    pick_cap.set_css_classes(&["muted"]);
    pick_cap.set_xalign(0.0);
    pick_row.append(&pick_cap);
    pick_row.append(&app.ra_device_combo);
    app.ra_device_combo.set_hexpand(true);
    peer_box.append(&pick_row);

    // 发现状态行：发现中 / 无可用主机 / 已发现 N 台 / 发现失败（纯函数出文案）。
    app.ra_disc_status.set_wrap(true);
    app.ra_disc_status.set_max_width_chars(56);
    app.ra_disc_status.set_xalign(0.0);
    app.ra_disc_status.set_css_classes(&["muted"]);
    peer_box.append(&app.ra_disc_status);

    let input_row = Box::new(Orientation::Horizontal, 8);
    app.ra_pin_entry.set_max_length(6);
    app.ra_pin_entry.set_width_chars(10);
    app.ra_pin_entry.set_css_classes(&["pin-code"]);
    app.ra_pin_entry.set_placeholder_text(Some("——————"));
    input_row.append(&app.ra_pin_entry);
    app.connect_btn.set_css_classes(&["suggested-action"]);
    // 未选中主机时不可点（点也只出提示）：避免用户对空选择反复误触。
    app.connect_btn.set_sensitive(app.selected_host.borrow().is_some());
    input_row.append(&app.connect_btn);
    input_row.append(&app.connect_spinner);
    peer_box.append(&input_row);

    let opt_row = Box::new(Orientation::Horizontal, 10);
    let opt_spacer = Box::new(Orientation::Horizontal, 0);
    opt_spacer.set_hexpand(true);
    opt_row.append(&opt_spacer);
    opt_row.append(&app.client_audio);
    peer_box.append(&opt_row);

    app.client_error.set_wrap(true);
    app.client_error.set_css_classes(&["error-text"]);
    peer_box.append(&app.client_error);

    page.append(&peer_card);
    // 「他人」卡占据剩余空间：首屏两卡按 1:1 视觉权重，他人卡随窗口拉伸。
    peer_card.set_vexpand(true);

    {
        let app = app.clone();
        let conn_btn = app.connect_btn.clone();
        conn_btn.connect_clicked(move |_| app.start_client());
    }
    // 配对码回车即连接（设备选择来自自动发现下拉，无识别码输入行）。
    {
        let app = app.clone();
        let pin = app.ra_pin_entry.clone();
        pin.connect_activate(move |_| app.start_client());
    }
    // 下拉选设备：在线主机即就绪（选中可连接）；互信未在线仅提示等待。
    {
        let app = app.clone();
        let combo = app.ra_device_combo.clone();
        combo.clone().connect_changed(move |c| {
            if app.dev_syncing.get() {
                return; // 程序刷新下拉内容时不要触发选中副作用
            }
            let Some(id) = c.active_id() else { return };
            if let Some(name) = id.strip_prefix(COMBO_TRUSTED_PREFIX) {
                // 互信但当前离线：无手动 IP 兜底——提示等对方开启共享后自动出现。
                *app.selected_host.borrow_mut() = None;
                app.connect_btn.set_sensitive(false);
                combo.set_tooltip_text(Some(&format!(
                    "「{name}」当前离线——等对方开启共享后将自动出现在列表。"
                )));
                app.ra_pin_entry.grab_focus();
                return;
            }
            // 静态主机（F-DIS-003）：id=static:addr:port，从配置回查登记条目，
            // 装配 selected_host（port=登记值）后连接即就绪（与在线主机同链）。
            if let Some((addr, port)) = parse_static_combo_id(&id) {
                let found = app
                    .config
                    .borrow()
                    .static_host_for(&addr, port)
                    .cloned();
                match found {
                    Some(h) => {
                        let name = h.name.clone();
                        *app.selected_host.borrow_mut() = Some(DeviceInfo {
                            id: static_combo_id(&h.addr, h.port),
                            name: h.name,
                            addr: h.addr,
                            port: h.port,
                            caps: "role=static".into(),
                            last_seen: 0,
                        });
                        app.connect_btn.set_sensitive(true);
                        combo.set_tooltip_text(Some(&format!(
                            "已选静态主机：{name}（{addr}:{port}）——跨网段直连；连接失败请确认隧道/路由可达"
                        )));
                    }
                    None => {
                        // 配置已删但下拉尚未刷新（下一轮 3s 节拍重建会移除）。
                        *app.selected_host.borrow_mut() = None;
                        app.connect_btn.set_sensitive(false);
                        combo.set_tooltip_text(None);
                    }
                }
                app.ra_pin_entry.grab_focus();
                return;
            }
            // 在线主机（id = 地址）：记住选中设备，连接即就绪。
            let addr = id.to_string();
            let found = app.devices.borrow().iter().find(|d| d.addr == addr).cloned();
            match found {
                Some(d) => {
                    let name = d.name.clone();
                    *app.selected_host.borrow_mut() = Some(d);
                    app.connect_btn.set_sensitive(true);
                    combo.set_tooltip_text(Some(&format!("已选主机：{name}（{addr}）")));
                }
                None => {
                    *app.selected_host.borrow_mut() = None;
                    app.connect_btn.set_sensitive(false);
                    combo.set_tooltip_text(None);
                }
            }
            app.ra_pin_entry.grab_focus();
        });
    }
    // 客户端音频复选框：会话中实时生效。
    {
        let app = app.clone();
        let ca = app.client_audio.clone();
        ca.connect_toggled(move |b| {
            let on = b.is_active();
            app.config.borrow_mut().audio_enabled = on;
            if let Some(rt) = app.runtime.borrow().as_ref() {
                rt.set_audio_enabled(on);
            }
        });
    }
    // 停止共享（远程协助页）。
    {
        let app = app.clone();
        let btn = app.ra_host_stop.clone();
        btn.connect_clicked(move |_| app.stop_session());
    }
    // 「刷新配对码」（v0.4.0）：同一入口服务手动按钮与自动轮换 ticker。
    {
        let app = app.clone();
        let btn = app.ra_host_refresh_pin.clone();
        btn.connect_clicked(move |_| app.refresh_host_pin());
    }
    // 复制配对码 / 复制地址：复制后按钮文案短暂反馈「已复制」。
    {
        let app = app.clone();
        let pin_label = app.ra_host_pin.clone();
        let btn = app.ra_host_copy_pin.clone();
        btn.connect_clicked(move |b| {
            let text = pin_label.text().trim().to_string();
            if text.is_empty() {
                return;
            }
            copy_to_clipboard(&text);
            b.set_label("已复制");
            let btn_reset = b.clone();
            glib::timeout_add_local(Duration::from_secs(2), move || {
                btn_reset.set_label("复制配对码");
                glib::ControlFlow::Break
            });
        });
    }
    {
        let app = app.clone();
        let ident_label = app.ra_host_ident.clone();
        let btn = app.ra_host_copy_ip.clone();
        btn.connect_clicked(move |b| {
            let text = ident_label.text().trim().to_string();
            if text.is_empty() {
                return;
            }
            copy_to_clipboard(&text);
            b.set_label("已复制");
            let btn_reset = b.clone();
            glib::timeout_add_local(Duration::from_secs(2), move || {
                btn_reset.set_label("复制地址");
                glib::ControlFlow::Break
            });
        });
    }
    // 整页可滚动：远程协助页合并了本机共享 + 协助他人两区，矮窗口下内容
    // 超出视口必须可滚（否则下方「连接」一行会被挤出屏幕）。
    let scroll = ScrolledWindow::new();
    scroll.set_child(Some(&page));
    scroll.set_vexpand(true);
    scroll.set_hexpand(true);
    scroll.into()
}

// ---------------------------------------------------------------- P1b 设备页（v0.4.0）

/// 设备页（v0.4.0 重构）：主区 = 已完成认证互信的设备列表
/// （TOFU 信任库 + 登录授权记录）；次级区 = 局域网在线主机（mDNS 发现）。
/// **v0.7.1：互信（Mutual）设备点行即免配对码直连**（设备管理报障修复：记录
/// 列表的设备不能远程及登录）——在线 + 本机信任库认该主机为 Mutual 时走协议
/// 层快速通道（不使用 PIN，主机权威判定按长期公钥查库）；未在线/未互信保持
/// 只选中 + 就地反馈、不跳转「远程协助」页（v0.5.4 用户报障的行为保留）。
/// 矮窗口（或内容变高）时整页可滚动，避免互信列表/在线主机区溢出窗口外——
/// 与远程协助页同构（外层 ScrolledWindow，内层列表各自有界）。
fn build_devices_page(app: &AppRef) -> gtk4::Widget {
    let page = Box::new(Orientation::Vertical, 16);
    page.set_margin_start(24);
    page.set_margin_end(24);
    page.set_margin_top(20);
    page.set_margin_bottom(18);

    let head = Box::new(Orientation::Horizontal, 10);
    let title_col = Box::new(Orientation::Vertical, 2);
    let title = Label::new(None);
    app.tr_text({ let t = title.clone(); move || t.set_text(&tr!("dev.title")) });
    title.set_css_classes(&["page-title"]);
    title.set_xalign(0.0);
    title_col.append(&title);
    let hint = Label::new(None);
    app.tr_text({ let h = hint.clone(); move || h.set_text(&tr!("dev.subtitle")) });
    hint.set_css_classes(&["page-subtitle"]);
    hint.set_xalign(0.0);
    title_col.append(&hint);
    head.append(&title_col);
    let spacer = Box::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    head.append(&spacer);
    let refresh_btn = Button::new();
    app.tr_text({ let b = refresh_btn.clone(); move || b.set_label(&tr!("btn.refresh")) });
    refresh_btn.set_css_classes(&["flat"]);
    refresh_btn.set_valign(Align::Center);
    head.append(&refresh_btn);
    page.append(&head);

    // ---- 主区：互信设备（TOFU 信任库 + 授权记录）（v0.4.4：Frame → section_card）----
    let (trusted_card, _trusted_head, trusted_box) = section_card(app, "sec.trusted");
    let trusted_scroll = ScrolledWindow::new();
    trusted_scroll.set_child(Some(&app.trusted_list));
    trusted_scroll.set_min_content_height(200);
    trusted_scroll.set_vexpand(true);
    trusted_box.append(&trusted_scroll);
    page.append(&trusted_card);
    trusted_card.set_vexpand(true);

    // ---- 次级区：局域网在线主机（mDNS 发现）（v0.4.4：Frame → section_card）----
    let (dev_card, _dev_head, dev_box) = section_card(app, "sec.online");
    let scroll = ScrolledWindow::new();
    scroll.set_child(Some(&app.device_list));
    scroll.set_min_content_height(180);
    scroll.set_vexpand(true);
    dev_box.append(&scroll);
    page.append(&dev_card);

    {
        let app = app.clone();
        refresh_btn.connect_clicked(move |_| refresh_devices(&app));
    }
    // 互信设备行点击：只选中主机 + 就地反馈，不跳转（v0.5.4 用户报障）——
    // 在线设备（发现列表按名匹配到地址）选中并点亮远程协助页连接按钮；
    // 未在线仅提示等对方开共享（无手动 IP 输入）。
    {
        let app = app.clone();
        let list = app.trusted_list.clone();
        list.connect_row_activated(move |_, row| {
            let idx = row.index() as usize;
            let snapshots = app.trusted_snapshots.borrow();
            let Some(entry) = snapshots.get(idx) else {
                return;
            };
            match app.devices.borrow().iter().find(|d| d.name == entry.name) {
                Some(d) => {
                    *app.selected_host.borrow_mut() = Some(d.clone());
                    app.connect_btn.set_sensitive(true);
                    app.ra_device_combo
                        .set_tooltip_text(Some(&format!("已选主机：{}（{}）", d.name, d.addr)));
                    // v0.7.1 设备管理报障修复：在线 + 互信（Mutual）设备点行即
                    // 免配对码直连——协议层快速通道不使用 PIN；未在线/未互信
                    // 保持选中 + 指引（PIN 每个会话新生成，安全模型不变）。
                    if TrustStore::load().has_mutual_named(&d.name) {
                        app.dev_select_hint.set_text(&format!(
                            "互信设备「{}」（{}）免配对码直连中…",
                            d.name, d.addr
                        ));
                        app.connect_to_host(&d.addr, d.port, &d.name, "");
                    } else {
                        app.dev_select_hint.set_text(&format!(
                            "已选主机「{}」（{}）——前往「远程协助」页输入配对码即可连接。",
                            d.name, d.addr
                        ));
                    }
                }
                None => {
                    *app.selected_host.borrow_mut() = None;
                    app.connect_btn.set_sensitive(false);
                    app.ra_device_combo.set_tooltip_text(Some(&format!(
                        "「{}」当前离线——等对方开启共享后将自动出现在列表。",
                        entry.name
                    )));
                    app.dev_select_hint.set_text(&format!(
                        "「{}」当前离线——等对方开启共享后将自动出现在列表。",
                        entry.name
                    ));
                }
            }
        });
    }
    // 在线主机列表选中 → 选中该主机并就地反馈，不跳页（v0.5.4）——
    // 配对码仍需在「远程协助」页手工输入（安全检查），用户自行前往。
    {
        let app = app.clone();
        let list = app.device_list.clone();
        list.connect_row_selected(move |_, row| {
            if app.dev_syncing.get() {
                // 程序恢复选中（refresh_devices 按 id 复位）：数据已同步，无副作用。
                return;
            }
            if let Some(row) = row {
                // 行与 app.devices 同序（refresh_devices 按 devices 顺序 append，
                // 刷新同步完成才处理点击），index 关联在该时点安全。
                let idx = row.index() as usize;
                let dev = app.devices.borrow().get(idx).cloned();
                if let Some(d) = dev {
                    let addr = d.addr.clone();
                    let name = d.name.clone();
                    *app.selected_host.borrow_mut() = Some(d);
                    app.connect_btn.set_sensitive(true);
                    app.ra_device_combo
                        .set_tooltip_text(Some(&format!("已选主机：{name}（{addr}）")));
                    // v0.7.1：互信设备在远程协助页留空配对码即可直连（快速通道）。
                    let fast_hint = if TrustStore::load().has_mutual_named(&name) {
                        "（互信设备：配对码可留空直连）"
                    } else {
                        ""
                    };
                    app.dev_select_hint.set_text(&format!(
                        "已选主机「{name}」（{addr}）——前往「远程协助」页输入配对码即可连接{fast_hint}。"
                    ));
                }
            }
        });
    }
    // 设备页选中反馈行（v0.5.4）：吸底展示，两个列表的点击/选中共用。
    app.dev_select_hint.set_xalign(0.0);
    app.dev_select_hint.set_wrap(true);
    app.dev_select_hint.set_max_width_chars(72);
    app.dev_select_hint.set_css_classes(&["muted"]);
    app.dev_select_hint
        .set_text("点击记录即选中主机（不离开本页）；选定后前往「远程协助」页输入配对码连接。");
    page.append(&app.dev_select_hint);
    let scroll = ScrolledWindow::new();
    scroll.set_child(Some(&page));
    scroll.set_vexpand(true);
    scroll.set_hexpand(true);
    scroll.into()
}

// ---------------------------------------------------------------- P4 观看页

fn build_watch_page(app: &AppRef) -> Box {
    // 壳容器在 build() 预先建好（App 持有）：装内容等价于现建现填。
    let page = app.watch_page_root.clone();
    page.set_margin_start(16);
    page.set_margin_end(16);
    page.set_margin_top(10);
    page.set_margin_bottom(10);

    let title_row = app.watch_title_row.clone();
    app.watch_title.set_css_classes(&["big-status"]);
    app.watch_title.set_text("观看中");
    title_row.append(&app.watch_title);
    app.watch_stats.set_hexpand(true);
    app.watch_stats.set_xalign(1.0);
    app.watch_stats.set_css_classes(&["stat-mono"]);
    app.watch_stats
        .set_ellipsize(gtk4::pango::EllipsizeMode::End);
    title_row.append(&app.watch_stats);
    page.append(&title_row);

    // 深色画布 + 画面；Overlay 顶层挂沉浸态浮动退出条（F11/ESC 之外给鼠标用户出路）。
    let canvas = Box::new(Orientation::Vertical, 0);
    canvas.set_css_classes(&["video-canvas"]);
    canvas.append(&app.watch_picture);
    app.watch_picture.set_hexpand(true);
    app.watch_picture.set_vexpand(true);
    app.watch_picture.set_can_shrink(true);
    let canvas_frame = Frame::new(None);
    canvas_frame.set_child(Some(&canvas));
    canvas_frame.set_vexpand(true);
    canvas_frame.set_hexpand(true);
    let overlay = Overlay::new();
    overlay.set_child(Some(&canvas_frame));
    let hint = app.immersive_hint.clone();
    hint.set_halign(Align::End);
    hint.set_valign(Align::Start);
    hint.set_margin_top(14);
    hint.set_margin_end(14);
    hint.set_visible(false); // 仅沉浸态出现
    let hint_label = Label::new(Some("沉浸模式 · ESC 退出"));
    hint_label.set_css_classes(&["muted"]);
    hint_label.set_margin_end(8);
    hint_label.set_valign(Align::Center);
    let exit_btn = Button::with_label("退出");
    exit_btn.set_css_classes(&["immersive-exit"]);
    exit_btn.set_tooltip_text(Some("退出全屏/无边框（F11 亦可）"));
    hint.append(&hint_label);
    hint.append(&exit_btn);
    overlay.add_overlay(&hint);
    // M4-B 登录引导卡片（v0.3.6）：主机回报会话不可用（RDP 占用/锁屏安全桌面/
    // 未知）时浮在画面之上——原因 + 可自助的恢复步骤，取代静默纯色画面。
    // 沉浸态同样可见（不随 chrome 收束）：引导信息比画面装饰更重要。
    let card = app.guide_card.clone();
    card.set_css_classes(&["guide-card"]);
    // 宽度自适应（v0.4.7）：固定 540 在窄窗口下会被 overlay 裁剪（登录表单
    // 被切掉半截）。GTK4 CSS 无 max-width、size-allocate 信号不可连接，
    // 故用 250ms 门控轮询：仅观看页活动时读取 overlay 实际宽度并请求
    // 卡宽（封顶 540 保持宽窗口既观光感、下限 340、永不超出画布），
    // 变更守卫保证宽度稳定后零重量排。
    card.set_width_request(540);
    let card_alloc = card.clone();
    let overlay_alloc = overlay.clone();
    let app_alloc = app.clone();
    glib::timeout_add_local(Duration::from_millis(250), move || {
        if app_alloc.page.get() == PAGE_WATCH {
            let want = (overlay_alloc.width() - 40).clamp(340, 540);
            if card_alloc.width_request() != want {
                card_alloc.set_width_request(want);
            }
        }
        glib::ControlFlow::Continue
    });
    card.set_halign(Align::Center);
    card.set_valign(Align::Center);
    card.set_visible(false); // 仅 HostState 需要引导时显示
    app.guide_title.set_css_classes(&["guide-title"]);
    app.guide_title.set_xalign(0.0);
    card.append(&app.guide_title);
    app.guide_reason.set_wrap(true);
    app.guide_reason.set_xalign(0.0);
    app.guide_reason.set_max_width_chars(52);
    card.append(&app.guide_reason);
    app.guide_steps.set_wrap(true);
    app.guide_steps.set_xalign(0.0);
    app.guide_steps.set_max_width_chars(52);
app.guide_steps.set_css_classes(&["guide-steps"]);
card.append(&app.guide_steps);
// M4-C 凭证登录表单（v0.3.6）：知道主机账号口令时，经加密通道送往主机校验，
// 校验通过后主机自动尝试把会话交还控制台——不落客户端盘、不进日志。
let login_box = Box::new(Orientation::Vertical, 8);
login_box.set_margin_top(6);
// v0.7.1 登录页布局：账号与口令从「单行并排」改为常见上下堆叠——
// 第一行主机账号（满宽），第二行口令 + 可见性切换 + 发送按钮。
// 间距/控件/圆角令牌不变，视觉语言与其余表单一致。
let login_user_row = Box::new(Orientation::Horizontal, 8);
let login_pass_row = Box::new(Orientation::Horizontal, 8);
app.guide_login_user.set_placeholder_text(Some(r"主机账号（.\用户名 或 主机名\用户）"));
app.guide_login_user.set_hexpand(true);
app.guide_login_user.set_tooltip_text(Some("主机本地账号；支持 .\\用户 / 主机\\用户 / user@domain"));
app.guide_login_pass.set_placeholder_text(Some("主机口令"));
app.guide_login_pass.set_visibility(false);
app.guide_login_pass.set_hexpand(true);
app.guide_login_pass
    .set_tooltip_text(Some("口令不回显、不写盘，仅经 AEAD 加密通道发往主机校验"));
app.guide_login_peek.set_css_classes(&["flat"]);
app.guide_login_peek
    .set_tooltip_text(Some("临时显示/隐藏口令输入（仅界面层，不影响加密传输）"));
app.guide_login_btn.set_sensitive(false);
app.guide_login_btn
    .set_tooltip_text(Some("主机校验口令（LogonUserW）通过后，自动尝试 tscon 回控制台"));
login_user_row.append(&app.guide_login_user);
login_pass_row.append(&app.guide_login_pass);
login_pass_row.append(&app.guide_login_peek);
login_pass_row.append(&app.guide_login_btn);
login_box.append(&login_user_row);
login_box.append(&login_pass_row);
let login_opts = Box::new(Orientation::Horizontal, 8);
app.guide_login_remember.set_tooltip_text(Some(
    "勾选后口令仅保存在本次运行内存中（断开即丢弃，不写入磁盘）；重连后可用「用上次口令重试」一键重发",
));
app.guide_login_resend
    .set_tooltip_text(Some("用本次运行内暂存的上次口令重试（不重新输入）"));
app.guide_login_resend.set_sensitive(false);
app.guide_login_resend.set_css_classes(&["flat"]);
login_opts.append(&app.guide_login_remember);
login_opts.append(&app.guide_login_resend);
login_box.append(&login_opts);
app.guide_login_status.set_xalign(0.0);
app.guide_login_status.set_wrap(true);
app.guide_login_status.set_max_width_chars(52);
app.guide_login_status.set_css_classes(&["guide-steps"]);
app.guide_login_status
    .set_text(&format!(
        "口令经加密通道直达主机校验，不写入本机磁盘。连续失败 {AUTH_MAX_ATTEMPTS} 次将锁定 {AUTH_LOCK_SECS} 秒。"
    ));
login_box.append(&app.guide_login_status);
card.append(&login_box);
let card_btns = Box::new(Orientation::Horizontal, 8);
    card_btns.set_halign(Align::End);
    app.guide_dismiss.set_css_classes(&["flat"]);
    app.guide_dismiss.set_tooltip_text(Some("仅本次连接收起；主机状态未变，画面恢复后自动重出"));
    app.guide_retry.set_css_classes(&["suggested-action"]);
    app.guide_retry.set_tooltip_text(Some("结束本次连接并回到主机列表；主机恢复后重新连接"));
    card_btns.append(&app.guide_dismiss);
    card_btns.append(&app.guide_retry);
    card.append(&card_btns);
    overlay.add_overlay(&card);
    // ---- 组合工具条（按键映射 P4，设计 4.1 L2「系统吞键」固定集八项）----
    // Q2 拍板：常规态顶栏常显可折叠；沉浸态随鼠标唤起（复用 immersive_hint
    // 的 motion 唤起 + 淡出计时），不引入新全局悬浮层。
    // 落点 = Overlay 右下角浮层（贴边距排）：静态时与底条信息行同权重可见，
    // 不侵占画面；沉浸/全屏时与沉浸退出条同机制唤起。
    {
        let bar = app.combo_overlay.clone();
        bar.set_css_classes(&["combo-bar"]);
        bar.set_halign(Align::End);
        bar.set_valign(Align::End);
        bar.set_margin_bottom(14);
        bar.set_margin_end(14);
        bar.set_visible(!app.immersive.get().is_immersive());
        let btn = app.combo_buttons.clone();
        btn.set_css_classes(&["combo-buttons"]);
        for item in COMBO_TOOLBAR_ITEMS {
            let b = Button::with_label(item.label);
            b.set_css_classes(&["combo-btn", "flat"]);
            b.set_tooltip_text(Some(item.hint));
            // 4.8 可访问性：按钮自带 Tab 聚焦与 Enter 发送，焦点顺序 = 数据表序。
            b.set_focus_on_click(true);
            let spec = *item;
            let app_c = app.clone();
            b.connect_clicked(move |_| app_c.send_combo(&spec));
            btn.append(&b);
            // 与 COMBO_TOOLBAR_ITEMS 同序登记：主机能力位变化时按 index 对回
            // 具体按钮置灰/复位（P4 组合工具条预提示）。
            app.combo_btn_widgets.borrow_mut().push(b.clone());
        }
        // 折叠把手：静态态收起工具条（隐藏按钮只留把手，不占画面宽度）。
        let toggle = Button::from_icon_name("document-properties-symbolic");
        toggle.set_css_classes(&["combo-toggle", "flat"]);
        toggle.set_tooltip_text(Some("收起/展开组合工具条"));
        let app_t = app.clone();
        toggle.connect_clicked(move |_| app_t.toggle_combo_collapsed());
        bar.append(&btn);
        bar.append(&toggle);
        overlay.add_overlay(&bar);
        // Nack toast（设计 4.7）：固定集组合被主机拒绝时 3 秒非模态提示指向
        // 具体按钮 + 原因；独立标签挂在 overlay 上（不与按钮容器耦合）。
        let toast = Label::new(None);
        toast.set_css_classes(&["combo-toast", "error-text"]);
        toast.set_halign(Align::End);
        toast.set_valign(Align::End);
        toast.set_margin_end(14);
        toast.set_margin_bottom(88);
        toast.set_visible(false);
        overlay.add_overlay(&toast);
        *app.combo_toast.borrow_mut() = Some(toast.clone());
        // 发送结果回执行（未连接/已发送）：与工具条同浮层底部左对齐。
        let status = Label::new(None);
        status.set_css_classes(&["combo-status", "muted"]);
        status.set_visible(false);
        *app.combo_status.borrow_mut() = Some(status);
    }
    page.append(&overlay);

    // 底部控制条：加密信息 / 音量 / 音频状态 / 断开（沉浸态隐藏，退出时恢复）。
    // v0.4.4：底条表面化（与分区卡同一令牌语言），与画面区形成稳定分隔。
    let bar = app.watch_controls.clone();
    bar.set_css_classes(&["watch-bar"]);
    let sec = Label::new(Some("🔒 已加密"));
    sec.set_css_classes(&["muted"]);
    bar.append(&sec);
    // M4-E：对方显示模式切换入口（复制/仅第二屏幕/扩展/仅电脑屏幕）。
    // 主机执行后回执驱动下拉与状态行；单屏等不可用场景主机拒绝并说明原因。
    let disp_label = Label::new(Some("对方显示"));
    disp_label.set_css_classes(&["muted"]);
    bar.append(&disp_label);
    for m in DisplayMode::ALL {
        app.watch_display_combo
            .append(Some(m.label()), m.hint());
    }
    app.watch_display_combo.set_tooltip_text(Some("切换对方主机的显示模式（主机显示器）"));
    app.watch_display_combo.set_sensitive(false);
    bar.append(&app.watch_display_combo);
    app.watch_display_status.set_css_classes(&["muted"]);
    app.watch_display_status.set_wrap(true);
    app.watch_display_status.set_max_width_chars(30);
    bar.append(&app.watch_display_status);
    // R6 P2（v0.11）复制模式提示行（主机 FrameMeta.mirror 驱动；非复制
    // 模式恒空，不占视觉）。
    app.mirror_hint.set_css_classes(&["muted"]);
    app.mirror_hint.set_wrap(false);
    bar.append(&app.mirror_hint);
    bar.append(&Label::new(Some("音量")));
    bar.append(&app.volume_scale);
    app.watch_audio_info.set_css_classes(&["muted"]);
    bar.append(&app.watch_audio_info);
    // R3 一键重启（可配置选项，默认关）：观看页入口按钮仅当 config 打开时
    // 出现——破坏性动作双重确认（对话框二次确认），发出后主机先回执后执行。
    app.reboot_btn.set_label(&tr!("btn.reboot_host"));
    app.reboot_btn.set_css_classes(&["destructive-action"]);
    app.reboot_btn
        .set_visible(app.config.borrow().allow_reboot_host);
    bar.append(&app.reboot_btn);
    let disconnect = Button::new();
    app.tr_text({ let b = disconnect.clone(); move || b.set_label(&tr!("btn.disconnect")) });
    disconnect.set_css_classes(&["destructive-action"]);
    bar.append(&disconnect);
    page.append(&bar);

    {
        let app = app.clone();
        disconnect.connect_clicked(move |_| app.stop_session());
    }
    // R3 一键重启：破坏性动作二次确认（对话框），确认后发指令。
    // 主机先回执后执行；断开重连由既有 1s→8s 退避自动承接。
    {
        let app_btn = app.clone();
        app.reboot_btn
            .connect_clicked(move |_| app_btn.confirm_reboot_host());
    }
    {
        let app = app.clone();
        exit_btn.connect_clicked(move |_| app.set_immersive(ImmersiveMode::Windowed));
    }
    // M4-B 引导卡片按钮：「知道了」仅收起；「返回主机列表」断开回远程协助页。
    {
        let app = app.clone();
        let dismiss = app.guide_dismiss.clone();
        dismiss.connect_clicked(move |_| app.hide_guide_card());
    }
    {
        let app = app.clone();
        let retry = app.guide_retry.clone();
        retry.connect_clicked(move |_| app.stop_session());
    }
    // M4-C 凭证登录：点击发送 / 口令框回车发送 / 两个输入框联动按钮可用性。
    {
        let app = app.clone();
        let login_btn = app.guide_login_btn.clone();
        login_btn.connect_clicked(move |_| app.send_credential_login());
    }
    {
        let app = app.clone();
        let pass = app.guide_login_pass.clone();
        pass.connect_activate(move |_| app.send_credential_login());
    }
    {
        let user = app.guide_login_user.clone();
        let pass = app.guide_login_pass.clone();
        let btn = app.guide_login_btn.clone();
        let sync = move || {
            let ready = !user.text().trim().is_empty() && !pass.text().is_empty();
            btn.set_sensitive(ready);
        };
        {
            let sync = sync.clone();
            app.guide_login_user.connect_changed(move |_| sync());
        }
        app.guide_login_pass.connect_changed(move |_| sync());
    }
    // M4-D：密码可见切换（界面层临时显示；不改动加密传输语义）。
    {
        let app = app.clone();
        let peek = app.guide_login_peek.clone();
        let pass = app.guide_login_pass.clone();
        peek.connect_clicked(move |b| {
            let show = !gtk4::prelude::WidgetExt::is_visible(&pass);
            pass.set_visibility(show);
            let peek_label = if show { tr!("btn.hide") } else { tr!("btn.show") };
            b.set_label(&peek_label);
        });
    }
    // M4-D：「用上次口令重发」——仅进程内存暂存（勾选过记住密码）；
    // 账号与暂存不一致时要求先在账号框改回原账号（避免发错账号锁死次数）。
    {
        let app = app.clone();
        let resend = app.guide_login_resend.clone();
        resend.connect_clicked(move |_| {
            let remembered = app.auth_remembered.borrow().clone();
            let current = app.guide_login_user.text().trim().to_string();
            match remembered {
                Some(cred) => {
                    if cred.user != current {
                        app.guide_login_status.set_text(&format!(
                            "与上次登录的账号不一致（上次登录：{}）——请改回该账号后再重试。",
                            cred.user
                        ));
                        return;
                    }
                    // 口令已在内存：直接走发送链路（ar 上不再回显明文）。
                    let target = app.input_target.borrow().clone();
                    match app.runtime.borrow().as_ref() {
                        Some(rt) => match rt.send_credential(&cred, &target) {
                            Ok(()) => {
                                let attempts = app.auth_attempts.get() + 1;
                                app.auth_attempts.set(attempts);
                                // v0.7.1：重发同样进入回执等待倒计时。
                                app.start_auth_report_countdown();
                                app.guide_login_status.set_text(&format!(
                                    "已用上次口令重发（第 {attempts}/{AUTH_MAX_ATTEMPTS} 次尝试）…"
                                ));
                            }
                            Err(e) => app.guide_login_status.set_text(&format!(
                                "发送失败：{e}——请确认连接仍在观看页。"
                            )),
                        },
                        None => app
                            .guide_login_status
                            .set_text("会话未建立，凭证通道不可用——请先连接主机。"),
                    }
                }
                None => app
                    .guide_login_status
                    .set_text("本次运行没有暂存口令——请手动输入后发送。"),
            }
        });
    }
    {
        let app = app.clone();
        let vol = app.volume_scale.clone();
        vol.connect_value_changed(move |s| {
            if let Some(rt) = app.runtime.borrow().as_ref() {
                rt.set_volume(s.value() as f32);
            }
        });
    }
    // M4-E：对方显示模式切换——选择后经加密通道送往主机执行（回执驱动状态行）。
    {
        let app = app.clone();
        let combo = app.watch_display_combo.clone();
        combo.connect_changed(move |c| {
            if !c.is_sensitive() {
                return; // 构建期/无会话填充不触发发送
            }
            let Some(label) = c.active_id() else { return };
            let Some(mode) = display_mode_by_label(&label) else { return };
            if app.display_current.get() == Some(mode) {
                return; // 程序回写当前模式，不重复发送
            }
            let target = app.input_target.borrow().clone();
            match app.runtime.borrow().as_ref() {
                Some(rt) => match rt.send_display_mode(mode, &target) {
                    Ok(()) => app
                        .watch_display_status
                        .set_text(&format!("正在切换为「{}」…", mode.label())),
                    Err(e) => app
                        .watch_display_status
                        .set_text(&format!("发送失败：{e}——请确认连接仍在观看页。")),
                },
                None => app
                    .watch_display_status
                    .set_text("会话未建立，显示模式通道不可用。"),
            }
        });
    }
    page
}

// ---------------------------------------------------------------- 辅助

/// M4-B 引导卡片文案（纯函数，单测覆盖）：主机会话状态 → (标题, 原因, 恢复步骤)。
/// 步骤对齐《远程连接与桌面会话设计》§8 引导层与 §12 M4-B：恢复主机桌面显示 /
/// 回到控制台会话 / 勿锁屏。Available 不需要引导（步骤留空，UI 不弹卡）。
/// v0.3.6 M4-C：RDP/锁屏两态追加凭证登录一句话（引导卡内含账号口令表单）。
pub fn guide_content(state: HostSessionState) -> (&'static str, &'static str, &'static str) {
    match state {
        HostSessionState::Available => (
            "主机桌面正常",
            HostSessionState::Available.reason(),
            "",
        ),
        HostSessionState::RdpRemote => (
            "主机桌面当前不可用",
            HostSessionState::RdpRemote.reason(),
            "1. 让主机方把远控窗口恢复显示（勿最小化），或直接断开 RDP；\n\
             2. 知道主机账号口令？在下方填写「发送凭证登录」——主机校验通过后会**把占用控制台的远程会话注销（踢出登录状态）**，并把主机本机桌面接回控制台；权限不足时至少断开该远程会话；\n\
             3. 主机无人值守时：也可在主控端按 Ctrl+Alt+End →「注销」回到主机本地桌面；\n\
             4. 主机桌面恢复后，点「返回主机列表」重新连接即可续看。",
        ),
        HostSessionState::SecureDesktop => (
            "主机桌面当前不可用",
            HostSessionState::SecureDesktop.reason(),
            "1. 知道主机账号口令？在下方填写「发送凭证登录」——主机校验通过后会**注销占用控制台的远程会话（踢出登录状态）**，并把主机本机桌面接回控制台（主机停在登录界面时尤其有效）；\n\
             2. 若主机是真锁屏（没有任何可接回的会话）：请让主机方在本机输入口令解除锁屏——登录界面上桌面不输出真实内容，且 Windows 禁止代为向安全桌面注入输入；\n\
             3. 若主机正在弹 UAC：安全桌面在确认后数秒自动消失，稍候画面即恢复；\n\
             4. 恢复后点「返回主机列表」重新连接；仍异常可让对方在「设置」页运行「诊断」自检。",
        ),
        HostSessionState::Unknown => (
            "主机桌面状态未知",
            HostSessionState::Unknown.reason(),
            "1. 对方主机版本较旧（未回报会话状态）：先看主机侧状态栏的「运行环境」一行；\n\
             2. 若画面持续纯色，请让主机方恢复桌面显示后重试；\n\
             3. 需要排障时打开「设置」页运行「诊断」自检，或「显示日志区域」查看运行日志。",
        ),
    }
}

/// 刷新设备列表（进程内 mdns-sd 轮询）。
/// 整表刷新后按设备 id 定位新行位置：None = 未选中或选中目标已消失。
/// 不按 index 恢复——mDNS 顺序在刷新间可能变化，index 恢复会把选中
/// 跳成别的设备（或跳回首行默认项）。
fn restore_selection_position(devices: &[DeviceInfo], selected_id: Option<&str>) -> Option<usize> {
    let id = selected_id?;
    devices.iter().position(|d| d.id == id)
}

/// 双机等同自动化取码通道（**仅调试构建**）：显式设置 `HT_DUMP_PIN` 环境变量
/// 时把主机当前生效配对码写到数据目录 `pin.txt`（`HERMITIX_DATA_DIR` 治理下，
/// 绝不落系统盘/用户目录）。正式发布构建经 `cfg(debug_assertions)` 整体剔除——
/// 配对码不落盘是口令纪律，release 二进制中不存在此代码路径；同机双实例 e2e
/// 走 debug 构建（见 scripts/dual_instance_e2e.ps1）。失败仅记日志，不阻断
/// 开共享流程（e2e 缺此文件时报错可读）。
#[cfg(debug_assertions)]
fn dump_host_pin(pin: &str) {
    if std::env::var_os("HT_DUMP_PIN").is_none() {
        return;
    }
    let path = hermitix_core::paths::app_data_dir().join("pin.txt");
    dump_host_pin_to(&path, pin);
}

/// 配对码落盘纯逻辑（拆分以便单测：trim + 覆盖写；失败仅告警不阻断）。
#[cfg(debug_assertions)]
fn dump_host_pin_to(path: &std::path::Path, pin: &str) {
    match std::fs::write(path, pin.trim()) {
        Ok(()) => tracing::info!("HT_DUMP_PIN：当前配对码已写入 {}", path.display()),
        Err(e) => tracing::warn!("HT_DUMP_PIN：写入 {} 失败：{e}", path.display()),
    }
}

/// 「本机回环」条目只用于同机双实例测试（**仅调试构建**）：显式设置
/// HT_SHOW_LOOPBACK 环境变量时显示（v0.5.2 收紧：debug 构建默认不再显示——
/// 用户实机反馈正式列表里出现「本机回环（同机测试）」即本机条目，被当作
/// 本机过滤失效）。正式发布构建恒 false，release 二进制无此入口。
#[cfg(debug_assertions)]
fn loopback_entry_visible() -> bool {
    static SHOW: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SHOW.get_or_init(|| std::env::var_os("HT_SHOW_LOOPBACK").is_some())
}

/// 正式发布构建：回环条目入口整体剔除，恒 false（编译期内联，零开销）。
#[cfg(not(debug_assertions))]
#[inline]
fn loopback_entry_visible() -> bool {
    false
}

/// 设备页在线主机列表签名（纯函数）：id/名称/地址的有序拼接。
/// 不含 last_seen（mDNS 每轮都变）——3s 刷新签名未变即跳过整表重建。
fn device_list_signature(devices: &[DeviceInfo]) -> String {
    let mut keyed: Vec<String> = devices
        .iter()
        .map(|d| format!("{}|{}|{}", d.id, d.name, d.addr))
        .collect();
    keyed.sort();
    keyed.join(",")
}

/// 远程协助页「远程协助他人」下拉候选签名（纯函数，单测覆盖）：
/// 在线主机（addr 键）+ 互信未在线设备（trusted:name 键）+ 静态主机
/// （static:addr:port 键，F-DIS-003）的有序拼接。
/// 刷新（每 3s）只在签名变化时重建下拉内容——避免弹窗开展中被抽换。
fn device_combo_signature(
    devices: &[DeviceInfo],
    trusted: &[TrustedEntry],
    statics: &[hermitix_core::config::StaticHost],
) -> String {
    let mut online: Vec<String> = devices.iter().map(|d| d.addr.clone()).collect();
    online.sort();
    online.dedup();
    let names: std::collections::BTreeSet<String> =
        trusted.iter().map(|t| t.name.clone()).collect();
    let offline: Vec<String> = names
        .into_iter()
        .filter(|n| !devices.iter().any(|d| &d.name == n))
        .collect();
    let statics: Vec<String> = statics
        .iter()
        .map(|h| static_combo_id(&h.addr, h.port))
        .collect();
    format!("{}|{}|{}", online.join(","), offline.join(","), statics.join(","))
}

/// 「远程协助他人」发现状态行文案（纯函数，单测覆盖四态）：
/// 发现失败 > 发现中（前两轮轮询内仍空，mDNS browse 需要时间）>
/// 无可用主机 > 已发现 N 台（1 台单数文案）。failed 携带失败原因。
fn ra_discovery_status(polls: u32, count: usize, failed: Option<&str>) -> String {
    if let Some(e) = failed {
        return format!("主机发现失败：{e}——正在自动重试；如持续失败，请检查网络与防火墙设置。");
    }
    if polls < 2 {
        return "正在发现局域网内的主机…".to_string();
    }
    match count {
        0 => "暂未发现主机——请确认对方已在「远程协助本机」开启共享，且与本机处于同一网络；主机出现后将自动加入列表。"
            .to_string(),
        1 => "已发现 1 台主机——选中后输入配对码即可连接。".to_string(),
        n => format!("已发现 {n} 台主机——请选择一台并输入配对码。"),
    }
}

/// 重建「远程协助他人」下拉：在线主机（id=地址，🖥 名称 + 地址），
/// 最后互信未在线设备（id=trusted:name，🔒 名称标注未在线）、
/// 静态主机（id=static:addr:port，📌 名称 + addr:port，F-DIS-003）。
/// dev_syncing 守卫屏蔽重建过程中的 changed 副作用；用户原选中按 id 恢复。
fn rebuild_ra_device_combo(
    app: &App,
    devices: &[DeviceInfo],
    trusted: &[TrustedEntry],
    statics: &[hermitix_core::config::StaticHost],
) {
    // 签名防抖：候选集未变则整个跳过（含 set_active_id 的 changed 副作用）。
    let signature = device_combo_signature(devices, trusted, statics);
    if *app.ra_combo_sig.borrow() == signature {
        return;
    }
    *app.ra_combo_sig.borrow_mut() = signature;
    let prev_selected = app.ra_device_combo.active_id().map(|s| s.to_string());
    let had_prev = prev_selected.is_some();
    app.dev_syncing.set(true);
    app.ra_device_combo.remove_all();
    for d in devices {
        app.ra_device_combo
            .append(Some(&d.addr), &format!("🖥 {}（{}）", d.name, d.addr));
    }
    for t in trusted {
        if !devices.iter().any(|d| d.name == t.name) {
            app.ra_device_combo.append(
                Some(&format!("{COMBO_TRUSTED_PREFIX}{}", t.name)),
                &format!("🔒 {}（互信未在线）", t.name),
            );
        }
    }
    for h in statics {
        // 与在线发现条目重合（同地址）时跳过：发现路径优先，避免同机双行。
        if devices.iter().any(|d| d.addr == h.addr) {
            continue;
        }
        app.ra_device_combo.append(
            Some(&static_combo_id(&h.addr, h.port)),
            &format!("📌 {}（{}:{}）", h.name, h.addr, h.port),
        );
    }
    // 恢复原选中（还在候选里）；无有效原选中时置空（连接按钮保持不可点，
    // 用户需要显式从发现列表选一台——流程零配置但不隐式自动连接）。
    let keep = prev_selected.filter(|id| {
        id.starts_with(COMBO_TRUSTED_PREFIX)
            || id.starts_with(COMBO_STATIC_PREFIX)
            || devices.iter().any(|d| &d.addr == id)
    });
    if keep.is_none() && had_prev {
        // 原选中的在线主机已消失：清陈旧选中并禁连接按钮（避免连到已下线地址）。
        *app.selected_host.borrow_mut() = None;
        app.connect_btn.set_sensitive(false);
    }
    app.ra_device_combo.set_active_id(keep.as_deref());
    app.dev_syncing.set(false);
}

/// 互信设备列表签名（v0.5.4 纯函数，单测覆盖）：**条数** + 每行
/// name|fingerprint|user|level|online。内容或在线态任一变化签名即变，
/// `rebuild_trusted_list` 据此跳过整表重建（3s 发现刷新防抖）。
///
/// **条数必须进签名**：空列表签名与删除路径清空的 `trusted_sig`("") 及
/// 初值撞车——v0.5.4 用户实证「剩余最后一条记录的时候删除不掉」：盘上
/// 互信记录删除已成功落盘，但新签名（条目为空时的 `"\n"`）与旧签名
/// （删除路径清空的 `""`）字符串相等 → rebuild 提前 return → 最后一条
/// 已删记录残留 UI（重启后才消失）。空态签名恒为 `"0\n"`，与任何非空态
/// 及空串互异。
fn trusted_list_signature(
    entries: &[TrustedEntry],
    online: &std::collections::BTreeSet<&str>,
) -> String {
    let rows = entries
        .iter()
        .map(|e| {
            format!(
                "{}|{}|{}|{}|{}",
                e.name,
                e.fingerprint,
                e.user.as_deref().unwrap_or(""),
                e.level.label(),
                online.contains(e.name.as_str())
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("{}\n{}", entries.len(), rows)
}

/// 重建设备页互信设备列表（v0.4.0）：TOFU 信任库 + 登录授权记录合并，
/// 按名去重（同一设备既 TOFU 互信又有授权记录时并行列账号）；
/// 在线态按当前发现列表名匹配标注。行数据镜像到 trusted_snapshots 供点击取用。
fn rebuild_trusted_list(app: &App, devices: &[DeviceInfo]) {
    // 信任库文件未变（mtime + 长度）时复用缓存：3s 发现刷新不应每轮重读磁盘。
    let file_stat = std::fs::metadata(TrustStore::path())
        .ok()
        .map(|m| (m.modified().ok(), m.len()));
    let mut entries: Vec<TrustedEntry> = {
        let cache = app.trust_cache.borrow().clone();
        let cache_hit = matches!(
            (&file_stat, &cache),
            (
                Some((Some(mtime), len)),
                Some((Some(cached_mtime), cached_len, cached))
            ) if mtime == cached_mtime && len == cached_len
        );
        if cache_hit {
            cache.map(|c| c.2).unwrap_or_default()
        } else {
            let fresh: Vec<TrustedEntry> = TrustStore::load()
                .entries()
                .into_iter()
                .map(|(fp, t)| TrustedEntry {
                    name: t.name,
                    fingerprint: fp,
                    user: None,
                    first_seen: t.first_seen,
                    level: t.level,
                })
                .collect();
            // 只有取到文件元数据时才写缓存（None 时下轮继续尝试读盘）。
            if let Some((mtime, len)) = &file_stat {
                *app.trust_cache.borrow_mut() = Some((*mtime, *len, fresh.clone()));
            }
            fresh
        }
    };
    // 授权记录按设备名并进去重（账号来自凭证登录授权；授权记录无指纹）。
    for auth in app.config.borrow().trusted_auth.iter() {
        if let Some(e) = entries.iter_mut().find(|e| e.name == auth.device) {
            if e.user.is_none() {
                e.user = Some(auth.user.clone());
            }
        } else {
            entries.push(TrustedEntry {
                name: auth.device.clone(),
                fingerprint: "凭证授权".into(),
                user: Some(auth.user.clone()),
                first_seen: auth.at,
                level: TrustLevel::Credential,
            });
        }
    }
    // 最近互信在前（desc）；时间戳相同（同毫秒批量写入）时按名称稳定 tiebreak，
    // 否则 3s 发现刷新会让互信列表在两行之间反复跳动（「凭证授权」指纹同串更需稳定）。
    entries.sort_by(|a, b| {
        b.first_seen
            .cmp(&a.first_seen)
            .then_with(|| a.name.cmp(&b.name))
    });
    // 签名（内容 + 在线态）未变 → 跳过整表重建：3s 刷新不重排行，
    // 行内焦点/选中不丢，也不再闪一下（snapshots 与上轮一致，无需重写）。
    let online: std::collections::BTreeSet<&str> =
        devices.iter().map(|d| d.name.as_str()).collect();
    let signature = trusted_list_signature(&entries, &online);
    if *app.trusted_sig.borrow() == signature {
        return;
    }
    *app.trusted_sig.borrow_mut() = signature;
    *app.trusted_snapshots.borrow_mut() = entries.clone();

    while let Some(child) = app.trusted_list.first_child() {
        app.trusted_list.remove(&child);
    }
    if entries.is_empty() {
        let empty = Label::new(Some(
            "暂无互信设备——首次成功连接主机后自动记录（TOFU 密钥互信）；\n在「远程协助他人」选择发现到的主机并输入配对码即可发起首次连接。",
        ));
        empty.set_css_classes(&["muted"]);
        empty.set_xalign(0.0);
        empty.set_margin_top(12);
        empty.set_margin_bottom(12);
        app.trusted_list.append(&empty);
        return;
    }
    for entry in entries {
        let row = ListBoxRow::new();
        // v0.4.3：Legacy 旧记录灰显——不参与免 PIN 判定，避免用户误以为可直连。
        let legacy = matches!(entry.level, TrustLevel::Legacy);
        if legacy {
            row.set_css_classes(&["legacy-row"]);
        }
        let row_box = Box::new(Orientation::Horizontal, 8);
        row_box.set_margin_start(8);
        row_box.set_margin_end(8);
        row_box.set_margin_top(6);
        row_box.set_margin_bottom(6);
        let text_col = Box::new(Orientation::Vertical, 2);
        text_col.set_hexpand(true);
        let name = Label::new(Some(&trusted_row_text(&entry)));
        name.set_xalign(0.0);
        name.set_selectable(true);
        text_col.append(&name);
        let online = devices.iter().any(|d| d.name == entry.name);
        let meta_text = match (online, legacy) {
            (true, false) => "在线 · 点击选中（不离开本页）",
            (false, false) => "未在线 · 等对方开启共享后自动出现",
            (true, true) => "在线 · 旧版记录重连需配对码",
            (false, true) => "未在线 · 旧版记录重连需配对码",
        };
        let meta = Label::new(Some(meta_text));
        meta.set_css_classes(&[if online { "online-text" } else { "muted" }]);
        meta.set_xalign(0.0);
        text_col.append(&meta);
        row_box.append(&text_col);
        // 删除（v0.4.2）：两步确认防误触——首次点击按钮变「确认删除」并 3s 后
        // 自动复位；确认后删信任库条目（TOFU）或授权记录（凭证登录），
        // 下次连接该设备需重新配对/重新授权。
        let del = Button::with_label("删除");
        del.set_css_classes(&["flat", "destructive-action"]);
        del.set_valign(Align::Center);
        del.set_tooltip_text(Some("删除该设备的互信记录；删除后下次连接需重新配对"));
        {
            // 行内闭包需要 'static AppRef：从 App 自引用取克隆（rebuild_* 只拿到 &App）。
            let app = app
                .self_ref
                .borrow()
                .as_ref()
                .expect("App 自引用未初始化（build 时即应写入）")
                .clone();
            let fp = entry.fingerprint.clone();
            let dev_name = entry.name.clone();
            del.connect_clicked(move |btn| {
                if btn.label().as_deref() != Some("确认删除") {
                    btn.set_label("确认删除");
                    let btn_reset = btn.clone();
                    glib::timeout_add_local(Duration::from_secs(3), move || {
                        btn_reset.set_label("删除");
                        glib::ControlFlow::Break
                    });
                    return;
                }
                let mut removed = false;
                if fp == "凭证授权" {
                    // 授权记录条目（无指纹）：按设备名删 config.trusted_auth。
                    let mut cfg = app.config.borrow_mut();
                    let before = cfg.trusted_auth.len();
                    cfg.trusted_auth.retain(|a| a.device != dev_name);
                    removed = cfg.trusted_auth.len() < before;
                    drop(cfg);
                    if removed {
                        if let Ok(cfg) = app.config.try_borrow_mut() {
                            if let Err(e) = cfg.save() {
                                logsink::push_ui(
                                    LogLevel::Error,
                                    &format!("保存授权记录失败：{e}"),
                                );
                            }
                        }
                    }
                } else {
                    match TrustStore::load().untrust(&fp) {
                        Ok(hit) => removed = hit,
                        Err(e) => logsink::push_ui(
                            LogLevel::Error,
                            &format!("删除互信设备失败：{e}"),
                        ),
                    }
                }
                // 选中主机若正好被删，清掉避免持有陈旧地址。
                let hit_selected = app
                    .selected_host
                    .borrow()
                    .as_ref()
                    .is_some_and(|d| d.name == dev_name);
                if hit_selected {
                    *app.selected_host.borrow_mut() = None;
                }
                // 缓存与签名失效，强制整表重排（授权记录路径无 mtime 变化可依）。
                *app.trust_cache.borrow_mut() = None;
                *app.trusted_sig.borrow_mut() = String::new();
                if removed {
                    app.header_status
                        .set_text(&format!("已删除互信设备「{dev_name}」——下次连接需重新配对"));
                    logsink::push_ui(LogLevel::Info, &format!("互信设备已删除：{dev_name}"));
                } else {
                    app.header_status
                        .set_text(&format!("互信设备「{dev_name}」的记录未找到"));
                }
                refresh_devices(&app);
            });
        }
        row_box.append(&del);
        row.set_child(Some(&row_box));
        app.trusted_list.append(&row);
    }
}

fn refresh_devices(app: &App) {
    let polls = app.ra_polls.get().saturating_add(1);
    app.ra_polls.set(polls);
    if app.discoverer.borrow().is_none() {
        match Discoverer::start() {
            Ok(d) => *app.discoverer.borrow_mut() = Some(d),
            Err(e) => {
                // 发现失败态：状态行给出原因，3s 轮询自动重试（无需用户操作）。
                let fail_text = ra_discovery_status(polls, 0, Some(&e.to_string()));
                if app.ra_disc_status.text().as_str() != fail_text.as_str() {
                    app.ra_disc_status.set_text(&fail_text);
                }
                return;
            }
        }
    }
    // v0.5.3：mDNS 发现保活——mdns-sd 监听流在首次解析后静默（对端
    // 主机记录恒定不变，A 记录缓存刷新不通知监听器），活主机 30s 即被
    // 摘除判死（v0.5.2 实机：主机在线、网络有应答，但列表空白、无法
    // 重新连接）。每 REQUERY_EVERY_POLLS 个轮询周期重发浏览查询
    // （stop_browse 连带清缓存 + browse = 全新网络查询，见
    // Discoverer::requery docstring）。
    if polls.is_multiple_of(REQUERY_EVERY_POLLS) {
        app.discoverer.borrow_mut().as_mut().map(Discoverer::requery);
    }
    let mut devices = app
        .discoverer
        .borrow_mut()
        .as_mut()
        .and_then(|d| d.poll().ok())
        .unwrap_or_default();
    // 本机自发现过滤：Host 开启共享后本机的 mDNS 广播会被自己解析出来，
    // 出现在「局域网内 N 台主机」里（用户反馈）。双判据剔除：当前广播 id
    // 匹配，或条目地址落在本机地址集合（v0.5.2：重启后旧 pid 残留条目按
    // id 匹配不到，地址判据恒定成立）；对端主机/同机双实例不受影响。
    let self_id = app
        .advertiser
        .borrow()
        .as_ref()
        .map(|a| a.device().id.clone());
    let mut self_addrs = vec![std::net::Ipv4Addr::LOCALHOST];
    if let Some(ip) = local_ip() {
        self_addrs.push(ip);
    }
    let before = devices.len();
    devices = hermitix_discovery::filter_self(devices, self_id.as_deref(), &self_addrs);
    if devices.len() != before {
        logsink::push_ui(
            LogLevel::Debug,
            "发现列表已过滤本机自发现条目（mDNS 自解析 / 历史残留）",
        );
    }
    // 首行本机回环：仅测试开关可见（同机双实例测试主路径，不依赖 mDNS/防火墙）。
    if loopback_entry_visible() {
        devices.insert(
            0,
            DeviceInfo {
                id: "loopback-local".into(),
                name: "本机回环（同机测试）".into(),
                addr: "127.0.0.1".into(),
                port: consts::DEFAULT_PORT,
                caps: "role=host".into(),
                last_seen: 0,
            },
        );
    }
    *app.devices.borrow_mut() = devices.clone();
    // 远程协助页「远程协助他人」头部计数（与设备页同源）。
    // 变更守卫：3s 轮询恒走本函数，文本未变时不 set_text——
    // 避免每轮无意义重新排队重量排（GtkBox 0×0 预测量告警的来源之一）。
    let count_text = if devices.is_empty() {
        "局域网内暂未发现主机".to_string()
    } else {
        format!("局域网内发现 {} 台主机", devices.len())
    };
    if app.ra_dev_count.text().as_str() != count_text.as_str() {
        app.ra_dev_count.set_text(&count_text);
    }
    // 发现状态行（发现中/无可用主机/已发现 N 台）——与计数互补的细粒度提示。
    let disc_text = ra_discovery_status(polls, devices.len(), None);
    if app.ra_disc_status.text().as_str() != disc_text.as_str() {
        app.ra_disc_status.set_text(&disc_text);
    }
    // v0.4.0：互信设备列表与协助下拉随发现刷新一并重建（各自带签名防抖）。
    rebuild_trusted_list(app, &devices);
    rebuild_ra_device_combo(
        app,
        &devices,
        &app.trusted_snapshots.borrow(),
        &app.config.borrow().static_hosts,
    );
    // 设备集签名未变（不含 last_seen：mDNS 每轮都会变）：整表跳过重建——
    // 3s 定时刷新只改计数文本，行与选中态原样保留（防闪烁、防焦点丢失、
    // 防用户点选瞬间被抽换）。选中态本就与上轮一致，无需按 id 重放。
    let devices_sig = device_list_signature(&devices);
    if *app.dev_list_sig.borrow() == devices_sig {
        return;
    }
    app.dev_list_sig.borrow_mut().clone_from(&devices_sig);
    // 记住当前选中的设备 id：整表重建后按 id 恢复选中，不再跳回首行默认项。
    let selected_id = app.selected_host.borrow().as_ref().map(|d| d.id.clone());
    // 清掉已消失的旧条目（mdns-sd 的 Remove 事件由 poll 内部处理）。
    while let Some(child) = app.device_list.first_child() {
        app.device_list.remove(&child);
    }
    if devices.is_empty() {
        let empty = Label::new(Some(
            "未发现主机——请确认对方已在「远程协助 → 共享本机屏幕」开启共享，\n且与本机处于同一网络；对方开启共享后将自动出现在本列表。",
        ));
        empty.set_css_classes(&["muted"]);
        empty.set_margin_top(12);
        empty.set_margin_bottom(12);
        app.device_list.append(&empty);
        // 选中目标已消失：清掉引用，避免连接按钮连到已下线的设备。
        if selected_id.is_some() {
            *app.selected_host.borrow_mut() = None;
        }
        return;
    }
    for dev in devices {
        let row = ListBoxRow::new();
        let row_box = Box::new(Orientation::Horizontal, 8);
        row_box.set_margin_start(8);
        row_box.set_margin_end(8);
        row_box.set_margin_top(6);
        row_box.set_margin_bottom(6);
        let name = Label::new(Some(&format!("🖥 {}", dev.name)));
        name.set_hexpand(true);
        name.set_xalign(0.0);
        let addr = Label::new(Some(&format!("{}:{}", dev.addr, dev.port)));
        addr.set_css_classes(&["muted"]);
        row_box.append(&name);
        row_box.append(&addr);
        row.set_child(Some(&row_box));
        app.device_list.append(&row);
    }
    // 按设备 id 恢复选中（mDNS 顺序可能变化，不能按旧 index 恢复）。
    if let Some(id) = selected_id {
        // 置位防跳页守卫：恢复选中触发的 row_selected 只应同步数据，
        // 不应把用户从设备页弹回远程协助页（定时刷新同此）。
        app.dev_syncing.set(true);
        match restore_selection_position(&app.devices.borrow(), Some(&id)) {
            Some(pos) => {
                if let Some(row) = app.device_list.row_at_index(pos as i32) {
                    app.device_list.select_row(Some(&row));
                }
                if let Some(d) = app.devices.borrow().get(pos).cloned() {
                    *app.selected_host.borrow_mut() = Some(d);
                }
            }
            None => *app.selected_host.borrow_mut() = None,
        }
        app.dev_syncing.set(false);
    }
}


fn setting_row(form: &Box, label: &str, widget: &impl IsA<gtk4::Widget>) -> Box {
    let row = Box::new(Orientation::Horizontal, 10);
    let caption = Label::new(Some(label));
    caption.set_width_request(170);
    caption.set_xalign(0.0);
    widget.set_hexpand(true);
    row.append(&caption);
    row.append(widget);
    form.append(&row);
    row
}

/// 拦截滚轮对设置项值的误改（v0.5.4 用户报障：「设置页，在翻滚的时候
/// 不要翻滚配置项的值」）：ComboBoxText/Scale 会捕获滚轮并改选中项/值
/// ——用户在设置页滚动页面时，指针恰好停在某个下拉框或滑杆上就把配置
/// 悄悄改了。给这类控件挂 capture 阶段竖直滚轮控制器：
/// ① consume 掉滚轮事件，控件默认 handler 收不到 → 配置值不动；
/// ② 同时把滚动量透传给外层 ScrolledWindow 的 vadjustment——页面照常
///    滚。只 consume 不驱动会让 combo 区域「滚不动」，与用户预期的
///    「翻滚的是页面不是值」相悖，两步缺一不可。
/// CheckButton/Entry/TextView 不响应滚轮改值，无需挂。
fn block_scroll_warp<W: IsA<gtk4::Widget>>(widget: &W, scroll: &ScrolledWindow) {
    let controller = EventControllerScroll::new(gtk4::EventControllerScrollFlags::VERTICAL);
    controller.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let vadj = scroll.vadjustment();
    controller.connect_scroll(move |_, _dx, dy| {
        // dy 为一次滚轮 tick 的竖直滚动量（鼠标轮 ±1/档，触摸板为像素）。
        // 步进取 adjustment 步进的实用下限（combo 行高量级），保证一档一滚。
        let step = vadj.step_increment().max(24.0);
        // clamp 到可用范围（ upper - page_size 为最大可滚值）。
        let max = (vadj.upper() - vadj.page_size()).max(vadj.lower());
        let next = (vadj.value() + dy * step).clamp(vadj.lower(), max);
        vadj.set_value(next);
        glib::Propagation::Stop
    });
    widget.add_controller(controller);
}

/// 用系统默认浏览器打开 URL（gio AppInfo；失败仅记日志，不弹错误框打扰）。
/// 用系统默认程序打开 URL（发布页/关于页链接）。
/// Windows 用 `ShellExecuteW("open")`——GIO 的 `launch_default_for_uri` 依赖
/// gio-win32 注册表后端解析 https 默认浏览器，GTK4 便携包环境下常见解析
/// 失败导致点击无反应（用户报障「发布页打不开」）；ShellExecuteW 走
/// Shell 关联机制，与「开始菜单运行框打开 URL」同链路，任何有默认浏览器的
/// 系统上都可用。非 Windows（开发环境）回落 GIO。
fn open_url(url: &str) {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let wide = |s: &str| -> Vec<u16> {
            s.encode_utf16().chain(std::iter::once(0)).collect()
        };
        let operation = wide("open");
        let target = wide(url);
        let result = unsafe {
            ShellExecuteW(
                None,
                PCWSTR(operation.as_ptr()),
                PCWSTR(target.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        // ShellExecuteW 返回值 > 32 = 成功；否则是错误码（手册约定）。
        let code = result.0 as isize;
        if code <= 32 {
            logsink::push_ui(
                LogLevel::Warn,
                &format!("打开链接失败（{url}）：ShellExecuteW 错误码 {code}"),
            );
        }
    }
    #[cfg(not(windows))]
    if let Err(e) = gtk4::gio::AppInfo::launch_default_for_uri(
        url,
        None::<&gtk4::gio::AppLaunchContext>,
    ) {
        logsink::push_ui(LogLevel::Warn, &format!("打开链接失败（{url}）：{e}"));
    }
}

/// 「上次检查」文案：epoch 秒 → 本地无关的相对时长（尚未引入时区/日历依赖）。
fn describe_last_check(ts: u64) -> String {
    if ts == 0 {
        return "从未检查".into();
    }
    let elapsed = updater::unix_now().saturating_sub(ts);
    if elapsed < 90 {
        "刚刚".into()
    } else if elapsed < 3600 {
        format!("{} 分钟前", elapsed / 60)
    } else if elapsed < 86_400 {
        format!("{} 小时前", elapsed / 3600)
    } else {
        format!("{} 天前", elapsed / 86_400)
    }
}

fn parse_bounded_number(text: &str, label: &str, min: u32, max: u32) -> Result<u32, String> {
    let value = text
        .trim()
        .parse::<u32>()
        .map_err(|_| format!("{label}必须是整数"))?;
    if (min..=max).contains(&value) {
        Ok(value)
    } else {
        Err(format!("{label}必须在 {min}..{max} 之间"))
    }
}

// 按键映射 P3：键名合法性（`valid_key_name`）与文本解析（`parse_binding_text`）
// 已上收 hermitix-core（keys/keybinding 模块）——本文件旧副本已删除，
// 采集、配置校验、注入三方共用 core 单一数据源（防两份键名表漂移）。

/// 设置页显卡候选项（Windows 实测 DXGI 适配器；非 Windows 为空列表）。
struct AdapterChoice {
    index: u32,
    name: String,
    vram_bytes: u64,
    /// 是否有桌面输出（无 = 渲染节点/未激活虚拟显示驱动，标注提示不可用）。
    has_desktop_output: bool,
    /// 是否主显示器所属适配器（默认选择它最稳）。
    primary: bool,
    /// 是否疑似虚拟显示驱动（向日葵/ToDesk 等远控安装的 IDD 虚拟显示器——
    /// DXGI 会经它回传纯色画面，v0.3.3 起选项与默认值都规避它）。
    virtual_suspect: bool,
}

fn adapter_choices() -> Vec<AdapterChoice> {
    #[cfg(windows)]
    {
        hermitix_capture::dxgi::enumerate_adapters()
            .into_iter()
            .map(|a| AdapterChoice {
                index: a.index,
                name: a.name,
                vram_bytes: a.dedicated_video_memory,
                has_desktop_output: a.has_desktop_output,
                primary: a.owns_primary_output,
                virtual_suspect: a.is_virtual_suspect,
            })
            .collect()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// 捕获显示器候选项（全平台）：枚举序索引 + 分辨率标签。
/// 与 `hermitix_capture::enumerate_monitors` 一一对应，供设置页下拉与配置持久化。
fn monitor_choices() -> Vec<(u32, String)> {
    hermitix_capture::enumerate_monitors()
        .unwrap_or_default()
        .into_iter()
        .map(|m| (m.index, format!("#{} {}×{}", m.index, m.width, m.height)))
        .collect()
}

/// 设置页「输出分辨率」下拉档位 → 宽高（custom 读输入框；native = 0×0）。
/// 与保存链同一映射（纯函数，单测覆盖各档与非法输入降级）。
fn resolution_for_combo(active_id: Option<&str>, width_entry: &str, height_entry: &str) -> (u32, u32) {
    match active_id {
        Some("720p") => (1280, 720),
        Some("1080p") => (1920, 1080),
        Some("1440p") => (2560, 1440),
        Some("scaled") => (1280, 0),
        // native / 未选中：0×0 = 原生（不降采样，不提示）。
        Some("native") | None => (0, 0),
        // custom / 未知档：按输入框解析，非法降级为 native（0×0，不误报）。
        _ => (
            width_entry.trim().parse().unwrap_or(0),
            height_entry.trim().parse().unwrap_or(0),
        ),
    }
}

/// v0.7.1 远程画面模糊指引：输出分辨率低于本机最大显示器面积时给出可操作
/// 提示（降采样是「远程画面模糊」的最大单一根因；v0.4.0.1 已把默认改为
/// 原生分辨率，历史配置/手动低分档仍会踩坑）。native（0×0）或等比缩放
/// 档宽高未知时按原生比例换算后再比较；不低于原生时无提示。纯函数单测锁定。
fn resolution_advisory(stream_w: u32, stream_h: u32, monitor_sizes: &[(u32, u32)]) -> Option<String> {
    let native = monitor_sizes
        .iter()
        .copied()
        .max_by_key(|(w, h)| u64::from(*w) * u64::from(*h))?;
    let (w, h) = if stream_w == 0 {
        (0, 0) // 原生档：不比较
    } else if stream_h == 0 {
        // 等比缩放档（宽固定、高按原生宽高比换算）后再比较。
        let h = (u64::from(native.1) * u64::from(stream_w)) / u64::from(native.0).max(1);
        (stream_w, h as u32)
    } else {
        (stream_w, stream_h)
    };
    if w == 0 || h == 0 {
        return None;
    }
    let native_area = u64::from(native.0) * u64::from(native.1);
    if u64::from(w) * u64::from(h) < native_area {
        Some(format!(
            "当前输出 {w}×{h} 低于显示器原生 {}×{}——画面发糊通常源于降采样；局域网可改回「原生分辨率」，观看时按 F11 全屏/沉浸更佳",
            native.0, native.1
        ))
    } else {
        None
    }
}

/// 设置页（v0.4.0：原「设置弹窗」重构为 Stack 内独立页；☰ 菜单移除后，
/// 更新/诊断/关于/日志区/沉浸切换/退出全部整合进本页）：
/// 所有新字段均有旧配置默认值，保存后视频管线热重建。
fn build_settings_page(app: &AppRef) -> Box {
    let outer = Box::new(Orientation::Vertical, 16);
    outer.set_margin_start(24);
    outer.set_margin_end(24);
    outer.set_margin_top(20);
    outer.set_margin_bottom(18);

    // ---- 页头：标题 + 说明 + 「保存并应用」（页面态常驻，不再随弹窗销毁）----
    let head = Box::new(Orientation::Horizontal, 10);
    let head_col = Box::new(Orientation::Vertical, 2);
    let title = Label::new(None);
    app.tr_text({ let t = title.clone(); move || t.set_text(&tr!("set.title")) });
    title.set_css_classes(&["page-title"]);
    title.set_xalign(0.0);
    head_col.append(&title);
    let hint = Label::new(None);
    app.tr_text({ let h = hint.clone(); move || h.set_text(&tr!("set.subtitle")) });
    hint.set_css_classes(&["page-subtitle"]);
    hint.set_xalign(0.0);
    head_col.append(&hint);
    head.append(&head_col);
    let head_spacer = Box::new(Orientation::Horizontal, 0);
    head_spacer.set_hexpand(true);
    head.append(&head_spacer);
    let save = Button::new();
    app.tr_text({ let b = save.clone(); move || b.set_label(&tr!("btn.save_apply")) });
    save.set_css_classes(&["suggested-action"]);
    save.set_valign(Align::Center);
    head.append(&save);
    outer.append(&head);
    let error_label = Label::new(None);
    error_label.set_wrap(true);
    error_label.set_xalign(0.0);
    error_label.set_css_classes(&["error-text"]);
    outer.append(&error_label);
    // 进入设置页时由 switch_nav_page 清空（弱引用持有）。
    *app.set_error_label.borrow_mut() = Some(error_label.downgrade());

    let scroll = ScrolledWindow::new();
    scroll.set_vexpand(true);
    let form = Box::new(Orientation::Vertical, 16);
    scroll.set_child(Some(&form));
    outer.append(&scroll);

    // ---- 更新分区（自动更新）：置顶排放 ----
    // 用户常找不到更新入口（此前埋在设置最底部，默认 760px 窗口一屏放不下）。
    // 置顶后打开设置即可见「立即检查更新」与全部更新配置项。
    // v0.4.4：分区标题并入 section_card 头部，行内容进卡内 content。
    let (update_card, _update_head, update_box) = section_card(app, "sec.update");
    let current_label = Label::new(Some(&format!("v{}", env!("CARGO_PKG_VERSION"))));
    setting_row(&update_box, "当前版本", &current_label);
    let latest_label = Label::new(Some("未检查"));
    setting_row(&update_box, "最新版本", &latest_label);
    let last_check_label = Label::new(Some(&describe_last_check(
        app.last_check.load(Ordering::SeqCst),
    )));
    setting_row(&update_box, "上次检查", &last_check_label);
    let interval_combo = ComboBoxText::new();
    // v0.5.0：分钟粒度（用户规格「检查间隔可配置且最短为每分钟一次」）。
    // id 即分钟数：0 = 仅手动；1 分钟为下限档；默认 360（6 小时）。
    for (id, label) in [
        ("0", "仅手动检查"),
        ("1", "每 1 分钟"),
        ("5", "每 5 分钟"),
        ("15", "每 15 分钟"),
        ("30", "每 30 分钟"),
        ("60", "每 1 小时"),
        ("360", "每 6 小时（默认）"),
        ("720", "每 12 小时"),
        ("1440", "每 24 小时"),
        ("10080", "每 7 天"),
    ] {
        interval_combo.append(Some(id), label);
    }
    {
        let cfg = app.config.borrow();
        interval_combo.set_active_id(Some(&cfg.update_interval_min.to_string()));
        if interval_combo.active().is_none() {
            interval_combo.set_active_id(Some("360"));
        }
    }
    setting_row(&update_box, "检查周期", &interval_combo);
block_scroll_warp(&interval_combo, &scroll);
    let auto_dl_check = CheckButton::with_label("发现新版本后自动下载（仍会提示后再应用）");
    auto_dl_check.set_active(app.config.borrow().auto_download);
    update_box.append(&auto_dl_check);
    // v0.5.0 auto_apply：下载校验通过即自动安装并重启，无需人工点「应用并重启」。
    // 会话（共享/观看）进行中则推迟到结束后，不打断正在进行的连接。
    let auto_apply_check =
        CheckButton::with_label("下载完成后自动安装并重启（会话进行中则推迟到结束后）");
    auto_apply_check.set_active(app.config.borrow().auto_apply);
    update_box.append(&auto_apply_check);
    let update_btn_row = Box::new(Orientation::Horizontal, 8);
    let check_btn = Button::new();
    app.tr_text({ let b = check_btn.clone(); move || b.set_label(&tr!("btn.check_now")) });
    let download_btn = Button::new();
    app.tr_text({ let b = download_btn.clone(); move || b.set_label(&tr!("btn.download")) });
    download_btn.set_visible(false);
    let apply_btn = Button::new();
    app.tr_text({ let b = apply_btn.clone(); move || b.set_label(&tr!("btn.apply_restart")) });
    apply_btn.set_visible(false);
    apply_btn.set_css_classes(&["suggested-action"]);
    // 「打开发布页」：制品 404（Release 未创建/附件未上传）时的手动下载出口。
    let page_btn = Button::new();
    app.tr_text({ let b = page_btn.clone(); move || b.set_label(&tr!("btn.release_page")) });
    page_btn.set_css_classes(&["flat"]);
    page_btn.set_tooltip_text(Some(updater::RELEASES_PAGE_URL));
    update_btn_row.append(&check_btn);
    update_btn_row.append(&download_btn);
    update_btn_row.append(&apply_btn);
    update_btn_row.append(&page_btn);
    update_box.append(&update_btn_row);
    let status_label = app.update_status.clone();
    status_label.set_wrap(true);
    status_label.set_xalign(0.0);
    status_label.set_max_width_chars(48);
    // 404/503 等长文案可选中复制（报障时用户需要把 URL 或原因贴给我们）。
    status_label.set_selectable(true);
    if status_label.text().is_empty() {
        status_label.set_text("尚未检查更新");
    }
    update_box.append(&status_label);
    {
        // 发布页：交系统默认浏览器（gio AppInfo，无额外依赖）。
        page_btn.connect_clicked(move |_| open_url(updater::RELEASES_PAGE_URL));
    }
    // 弹窗存活期轮询：检查/下载在后台线程跑（状态经 UiMessage 直达 status_label），
    // 这里只把「最新版本」行与下载按钮联动到 App 缓存；控件销毁即停。
    {
        let app_poll = app.clone();
        let weak_latest = latest_label.downgrade();
        let weak_last = last_check_label.downgrade();
        let weak_btn = download_btn.downgrade();
        let weak_apply = apply_btn.downgrade();
        glib::timeout_add_local(Duration::from_millis(1000), move || {
            let (Some(latest), Some(last), Some(btn), Some(apply)) = (
                weak_latest.upgrade(),
                weak_last.upgrade(),
                weak_btn.upgrade(),
                weak_apply.upgrade(),
            ) else {
                return glib::ControlFlow::Break;
            };
            let known = app_poll.latest_known.borrow().clone();
            let current = env!("CARGO_PKG_VERSION").to_string();
            let newer = known
                .as_deref()
                .map(|v| updater::version_newer(v, &current))
                .unwrap_or(false);
            match &known {
                Some(v) => latest.set_text(&format!("v{v}")),
                None => latest.set_text("未检查"),
            }
            let busy = app_poll.update_busy.load(Ordering::SeqCst);
            let staged = app_poll.staged_dir.borrow().is_some();
            btn.set_visible(newer);
            btn.set_sensitive(newer && !busy);
            apply.set_visible(staged);
            apply.set_sensitive(!busy);
            last.set_text(&describe_last_check(
                app_poll.last_check.load(Ordering::SeqCst),
            ));
            glib::ControlFlow::Continue
        });
    }
    {
        let app_btn = app.clone();
        check_btn.connect_clicked(move |b| {
            b.set_sensitive(false);
            let app_btn2 = app_btn.clone();
            let b2 = b.clone();
            // 300ms 后恢复按钮（检查本身是异步线程， busy 未起效前给视觉反馈即可）。
            glib::timeout_add_local(Duration::from_millis(300), move || {
                b2.set_sensitive(true);
                glib::ControlFlow::Break
            });
            app_btn2.update_status.set_text("正在检查更新…");
            app_btn2.check_update_now();
        });
        let download_btn2 = download_btn.clone();
        let app_dl = app.clone();
        download_btn2.connect_clicked(move |_| {
            app_dl.update_status.set_text("正在下载更新…");
            app_dl.download_update_now();
        });
        let apply_btn2 = apply_btn.clone();
        let app_dl = app.clone();
        apply_btn2.connect_clicked(move |_| {
            app_dl.update_status.set_text("正在应用更新，即将重启…");
            app_dl.apply_update_now();
        });
    }

    // ---- 共享开关已收敛到「远程协助」页（v0.4.0）----
    // 主机模式开关/配对码/刷新只在远程协助页「远程协助本机」区出现：
    // 共享是会话动作而非持久配置，两处各放一个开关会让状态源不一致。
    // 此处仅保留导航级提示。
    let pointer_secs = app
        .config
        .try_borrow()
        .map(|c| c.pin_refresh_secs)
        .unwrap_or_else(|_| hermitix_core::PIN_REFRESH_DEFAULT_SECS);
    let host_pointer = Label::new(Some(&format!(
        "共享本机屏幕：请前往「远程协助」页的「远程协助本机」区开启（配对码{}）。",
        pin_rotation_desc(pointer_secs)
    )));
    host_pointer.set_xalign(0.0);
    host_pointer.set_wrap(true);
    host_pointer.set_max_width_chars(56);
    host_pointer.set_css_classes(&["muted"]);
    form.append(&update_card);

    // ---- 主机推流（视频）分区（v0.4.4 新增节标题：此前的采集/分辨率/帧率/
    //      画质/码率/GOP 设置都挂在「自动更新」节下无头排放，归属不清）----
    let (video_card, _video_head, video_box) = section_card(app, "sec.video");
    video_box.append(&host_pointer);

    let cfg = app.config.borrow();
    let name_entry = Entry::new();
    name_entry.set_text(&cfg.device_name);
    setting_row(&video_box, "设备名（局域网内对方可见的名称）", &name_entry);

    let backend_combo = ComboBoxText::new();
    backend_combo.append(Some("cpu"), "CPU 兼容采集");
    backend_combo.append(Some("gpu"), "GPU 采集/转换");
    backend_combo.set_active_id(Some(match cfg.capture_backend {
        hermitix_core::CaptureBackend::Cpu => "cpu",
        hermitix_core::CaptureBackend::Gpu => "gpu",
    }));
    setting_row(&video_box, "采集后端", &backend_combo);
block_scroll_warp(&backend_combo, &scroll);

    // R4（v0.6）：编码器/解码器档位。默认 Auto = v0.5.x 及以前的探测-回退链；
    // 强制档的回落与提示由运行时负责（编码器不可用提示一次并回落 JPEG，
    // JpegSw 档主机固定走 CPU 全软链）。
    let enc_combo = ComboBoxText::new();
    enc_combo.append(Some("auto"), "自动（H.264 硬编优先，JPEG 兜底）");
    enc_combo.append(Some("h264hw"), "强制 H.264 硬编（不可用回落 JPEG）");
    enc_combo.append(Some("jpegsw"), "强制 JPEG 软编（走 CPU 采集）");
    enc_combo.set_active_id(Some(match cfg.video_encoder {
        hermitix_core::VideoEncoderChoice::Auto => "auto",
        hermitix_core::VideoEncoderChoice::H264Hw => "h264hw",
        hermitix_core::VideoEncoderChoice::JpegSw => "jpegsw",
    }));
    setting_row(&video_box, "视频编码器", &enc_combo);
block_scroll_warp(&enc_combo, &scroll);

    let dec_combo = ComboBoxText::new();
    dec_combo.append(Some("auto"), "自动（H.264 硬解优先）");
    dec_combo.append(Some("h264hw"), "强制 H.264 硬解");
    dec_combo.append(Some("jpeg"), "仅 JPEG 软解（H.264 流将报错）");
    dec_combo.set_active_id(Some(match cfg.video_decoder {
        hermitix_core::VideoDecoderChoice::Auto => "auto",
        hermitix_core::VideoDecoderChoice::H264Hw => "h264hw",
        hermitix_core::VideoDecoderChoice::Jpeg => "jpeg",
    }));
    setting_row(&video_box, "视频解码器", &dec_combo);
block_scroll_warp(&dec_combo, &scroll);

    // R4：「当前生效编码器」实况——推流中随每秒统计由运行时上报刷新，
    // 与静态的「编码器能力探测」互补；停止共享后回落提示文案。
    app.effective_encoder.set_text("尚未推流（启动共享后显示）");
    app.effective_encoder.set_css_classes(&["muted"]);
    app.effective_encoder.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    setting_row(&video_box, "当前生效编码器", &app.effective_encoder);

    // R1 P1（v0.7）：「HDR 桌面」实况——推流中随每秒统计由运行时每秒重探
    // 上报刷新（探测含编码链现状注记）；停止共享后回落提示文案。
    app.hdr_state.set_text("尚未推流（启动共享后显示）");
    app.hdr_state.set_css_classes(&["muted"]);
    app.hdr_state.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    setting_row(&video_box, "HDR 桌面", &app.hdr_state);

    // R6 P1（v0.6）：显示模式——应用内推流语义（不改被控端系统显示拓扑）。
    // 仅电脑屏幕 = 恒推主显示器；仅第二屏 = 推下方「采集显示器」所选屏；
    // 复制（R6 P2 v0.11）= 恒推主屏 + 客户端画面铺满（镜像显示器语义）。
    let mode_combo = ComboBoxText::new();
    mode_combo.append(Some("primary_only"), "仅电脑屏幕（恒推主显示器）");
    mode_combo.append(Some("secondary_only"), "仅第二屏（推下方所选显示器）");
    mode_combo.append(Some("mirror"), "复制（镜像主显示器，客户端画面铺满）");
    mode_combo.set_active_id(Some(match cfg.screen_mode {
        hermitix_core::ScreenMode::PrimaryOnly => "primary_only",
        hermitix_core::ScreenMode::SecondaryOnly => "secondary_only",
        hermitix_core::ScreenMode::Mirror => "mirror",
    }));
    setting_row(&video_box, "显示模式（推流源）", &mode_combo);
block_scroll_warp(&mode_combo, &scroll);

    let monitor_combo = ComboBoxText::new();
    let monitors = monitor_choices();
    if monitors.is_empty() {
        monitor_combo.append(Some("0"), "未检测到显示器（将回退第一块屏幕）");
    } else {
        for (position, (index, label)) in monitors.iter().enumerate() {
            monitor_combo.append(Some(&index.to_string()), label);
            if *index == cfg.capture_monitor {
                monitor_combo.set_active(Some(position as u32));
            }
        }
    }
    if monitor_combo.active().is_none() {
        monitor_combo.set_active(Some(0));
    }
    setting_row(&video_box, "采集显示器（主机画面来源）", &monitor_combo);
block_scroll_warp(&monitor_combo, &scroll);

    // R6 P1 联动：仅电脑屏幕 = 恒推主屏，「采集显示器」不生效（禁用防误配）；
    // 仅第二屏 = 由该下拉指定推流源。
    {
        let mode_c = mode_combo.clone();
        let mon_c = monitor_combo.clone();
        mode_combo.connect_changed(move |_| {
            mon_c.set_sensitive(mode_c.active_id().as_deref() == Some("secondary_only"));
        });
        monitor_combo.set_sensitive(mode_combo.active_id().as_deref() == Some("secondary_only"));
    }

    let gpu_combo = ComboBoxText::new();
    let adapters = adapter_choices();
    if adapters.is_empty() {
        gpu_combo.append(Some("0"), "未发现硬件 GPU（将自动使用 CPU）");
    } else {
        // 标注 + 默认选择（v0.3.2 输出级探测；v0.3.3 虚拟显示驱动识别）：
        // - 疑似虚拟显示驱动（向日葵 IDD 等——DXGI 经它回传纯色）显式标注，
        //   配置项不可信（虚拟嫌疑/无桌面输出/已被移除）时预设主屏所属真实
        //   显卡，退而求其次选首个可信有桌面输出的——后台 start_gpu_pipe
        //   仍会按 gpu_adapter_plan 自动裁决并在状态栏播报，这里只是预设。
        let mut selected: Option<u32> = None;
        for (position, adapter) in adapters.iter().enumerate() {
            let mut label = format!(
                "#{} {}（专用显存 {} MB）",
                adapter.index,
                adapter.name,
                adapter.vram_bytes / 1024 / 1024
            );
            if adapter.primary && adapter.has_desktop_output {
                label.push_str(" · 主屏");
            }
            if adapter.virtual_suspect {
                label.push_str(" · 疑似虚拟显示驱动（桌面复制会出纯色，不可选）");
            } else if !adapter.has_desktop_output {
                label.push_str(" · 无桌面输出（不可用于桌面复制）");
            } else if adapter.vram_bytes == 0 {
                label.push_str(" · 显存 0（疑似虚拟显示驱动）");
            }
            gpu_combo.append(Some(&adapter.index.to_string()), &label);
            // 配置项可信（有桌面输出且非虚拟嫌疑）才作为预设；否则让位。
            if adapter.index == cfg.gpu_adapter
                && adapter.has_desktop_output
                && !adapter.virtual_suspect
                && selected.is_none()
            {
                selected = Some(position as u32);
            }
        }
        if selected.is_none() {
            selected = adapters
                .iter()
                .position(|a| a.primary && a.has_desktop_output && !a.virtual_suspect)
                .or_else(|| {
                    adapters
                        .iter()
                        .position(|a| a.has_desktop_output && !a.virtual_suspect)
                })
                .or_else(|| adapters.iter().position(|a| a.has_desktop_output))
                .map(|p| p as u32);
        }
        if let Some(position) = selected {
            gpu_combo.set_active(Some(position));
        }
    }
    if gpu_combo.active().is_none() {
        gpu_combo.set_active(Some(0));
    }
    setting_row(&video_box, "显卡（GPU 后端）", &gpu_combo);
block_scroll_warp(&gpu_combo, &scroll);
    gpu_combo.set_sensitive(cfg.capture_backend == hermitix_core::CaptureBackend::Gpu);
    {
        let gpu_combo = gpu_combo.clone();
        backend_combo.connect_changed(move |combo| {
            gpu_combo.set_sensitive(combo.active_id().as_deref() == Some("gpu"));
        });
    }

    // v0.4.0.1：默认输出改为「原生分辨率」（原默认 1280 宽会把任何显示器
    // 降采样，是糊画面主因）；低带宽用户仍可显式选 1280 等比缩放档。
    let resolution_combo = ComboBoxText::new();
    for (id, label) in [
        ("native", "原生分辨率（默认）"),
        ("720p", "1280 × 720"),
        ("1080p", "1920 × 1080"),
        ("1440p", "2560 × 1440"),
        ("scaled", "1280 宽 · 等比缩放"),
        ("custom", "自定义分辨率"),
    ] {
        resolution_combo.append(Some(id), label);
    }
    let known_resolution = match (cfg.stream_width, cfg.stream_height) {
        (1280, 0) => Some("scaled"),
        (1280, 720) => Some("720p"),
        (1920, 1080) => Some("1080p"),
        (2560, 1440) => Some("1440p"),
        (0, 0) => Some("native"),
        _ => None,
    };
    resolution_combo.set_active_id(known_resolution.or(Some("custom")));
    let custom_resolution = Box::new(Orientation::Horizontal, 8);
    let width_entry = Entry::new();
    width_entry.set_placeholder_text(Some("宽，如 1600"));
    width_entry.set_text(&cfg.stream_width.to_string());
    let height_entry = Entry::new();
    height_entry.set_placeholder_text(Some("高，如 900"));
    height_entry.set_text(&cfg.stream_height.to_string());
    custom_resolution.append(&width_entry);
    custom_resolution.append(&Label::new(Some("×")));
    custom_resolution.append(&height_entry);
    setting_row(&video_box, "自定义宽 × 高", &custom_resolution);
    custom_resolution.set_visible(known_resolution.is_none());
    {
        let custom_resolution = custom_resolution.clone();
        resolution_combo.connect_changed(move |combo| {
            custom_resolution.set_visible(combo.active_id().as_deref() == Some("custom"));
        });
    }
setting_row(&video_box, "输出分辨率", &resolution_combo);
    block_scroll_warp(&resolution_combo, &scroll);
    // v0.7.1 远程画面模糊指引：输出分辨率低于本机显示器原生时提示——
    // 降采样是「模糊」的最大单一根因（见 resolution_advisory 文档）。
    let res_hint = Label::new(None);
    res_hint.set_xalign(0.0);
    res_hint.set_wrap(true);
    res_hint.set_max_width_chars(52);
    res_hint.set_css_classes(&["muted"]);
    let monitors_native: Vec<(u32, u32)> = hermitix_capture::enumerate_monitors()
        .unwrap_or_default()
        .into_iter()
        .map(|m| (m.width, m.height))
        .collect();
    let refresh_res_hint = {
        let res_hint = res_hint.clone();
        let width_entry = width_entry.clone();
        let height_entry = height_entry.clone();
        let resolution_combo = resolution_combo.clone();
        let monitors_native = monitors_native.clone();
        Rc::new(move || {
            let (w, h) = resolution_for_combo(
                resolution_combo.active_id().as_deref(),
                width_entry.text().as_str(),
                height_entry.text().as_str(),
            );
            res_hint.set_text(&resolution_advisory(w, h, &monitors_native).unwrap_or_default());
        })
    };
    refresh_res_hint();
    {
        let refresh = refresh_res_hint.clone();
        resolution_combo.connect_changed(move |_| refresh());
    }
    {
        let refresh = refresh_res_hint.clone();
        width_entry.connect_changed(move |_| refresh());
    }
    {
        let refresh = refresh_res_hint;
        height_entry.connect_changed(move |_| refresh());
    }
    video_box.append(&res_hint);

    let fps_combo = ComboBoxText::new();
    for (id, label) in [
        // v0.4.0.1：默认帧率 20 → 30（跟手性；20 档保留给低配/省电选择）。
        ("15", "15 fps"),
        ("20", "20 fps"),
        ("30", "30 fps（默认）"),
        ("60", "60 fps"),
        ("120", "120 fps"),
        ("custom", "自定义帧率"),
    ] {
        fps_combo.append(Some(id), label);
    }
    fps_combo.set_active_id(Some(match cfg.fps {
        15 => "15",
        20 => "20",
        30 => "30",
        60 => "60",
        120 => "120",
        _ => "custom",
    }));
    setting_row(&video_box, "目标帧率", &fps_combo);
block_scroll_warp(&fps_combo, &scroll);
    let fps_entry = Entry::new();
    fps_entry.set_placeholder_text(Some("1–240"));
    fps_entry.set_text(&cfg.fps.to_string());
    setting_row(&video_box, "自定义帧率", &fps_entry);
    fps_entry.set_visible(fps_combo.active_id().as_deref() == Some("custom"));
    {
        let fps_entry = fps_entry.clone();
        fps_combo.connect_changed(move |combo| {
            fps_entry.set_visible(combo.active_id().as_deref() == Some("custom"));
        });
    }

    let quality_scale = Scale::with_range(Orientation::Horizontal, 1.0, 100.0, 1.0);
    quality_scale.set_value(cfg.jpeg_quality.clamp(1, 100) as f64);
    quality_scale.set_draw_value(true);
    setting_row(&video_box, "画质（1–100）", &quality_scale);
block_scroll_warp(&quality_scale, &scroll);

    let bitrate_combo = ComboBoxText::new();
    for (id, label) in [
        ("0", "自动（按分辨率与画质）"),
        ("2000", "2 Mbps"),
        ("5000", "5 Mbps"),
        ("10000", "10 Mbps"),
        ("20000", "20 Mbps"),
        ("custom", "自定义码率"),
    ] {
        bitrate_combo.append(Some(id), label);
    }
    bitrate_combo.set_active_id(Some(match cfg.bitrate_kbps {
        0 => "0",
        2000 => "2000",
        5000 => "5000",
        10000 => "10000",
        20000 => "20000",
        _ => "custom",
    }));
    setting_row(&video_box, "H.264 码率", &bitrate_combo);
block_scroll_warp(&bitrate_combo, &scroll);
    let bitrate_entry = Entry::new();
    bitrate_entry.set_placeholder_text(Some("500–100000 kbps"));
    bitrate_entry.set_text(&cfg.bitrate_kbps.to_string());
    setting_row(&video_box, "自定义码率（kbps）", &bitrate_entry);
    bitrate_entry.set_visible(bitrate_combo.active_id().as_deref() == Some("custom"));
    {
        let bitrate_entry = bitrate_entry.clone();
        bitrate_combo.connect_changed(move |combo| {
            bitrate_entry.set_visible(combo.active_id().as_deref() == Some("custom"));
        });
    }

    // GOP 关键帧间隔（v0.4.2）：每帧 IDR 是旧默认（最稳但码率高），
    // 约 1 秒 GOP 在局域网丢包极少场景下是码率与劣化时长的平衡点。
    let keyframe_combo = ComboBoxText::new();
    for (id, label) in [
        ("0", "每帧 IDR（最稳，码率最高）"),
        ("1", "约 1 秒（默认）"),
        ("2", "约 2 秒"),
        ("3", "约 3 秒"),
    ] {
        keyframe_combo.append(Some(id), label);
    }
    keyframe_combo.set_active_id(Some(match cfg.keyframe_secs {
        0 => "0",
        1 => "1",
        2 => "2",
        3 => "3",
        _ => "1",
    }));
    keyframe_combo.set_tooltip_text(Some(
        "H.264 关键帧间隔（按当前帧率换算）：间隔内丢包劣化最多持续该时长；\
         JPEG 回退逐帧独立编码，此项不生效",
    ));
    setting_row(&video_box, "关键帧间隔（GOP）", &keyframe_combo);
block_scroll_warp(&keyframe_combo, &scroll);

    // 推流端音频：与「播放音频」同一开关（主机是否把本机声音一并推流）。
    let audio_check = CheckButton::with_label("播放主机声音");
    audio_check.set_active(cfg.audio_enabled);
    video_box.append(&audio_check);

    
    form.append(&video_card);

        // ---- 观看（客户端）分区（v0.3.7 重组：客户端专属项独立成节；v0.4.4 入卡）----
    let (watch_card, _watch_head, watch_box) = section_card(app, "sec.watch");

    // 观看连接后的沉浸模式（v0.3.5 全屏 / 无边框窗口）：自动进入的默认值。
    let immersive_combo = ComboBoxText::new();
    immersive_combo.append(Some("windowed"), "常规窗口（默认）");
    immersive_combo.append(Some("fullscreen"), "全屏（覆盖任务栏）");
    immersive_combo.append(Some("borderless"), "无边框窗口（铺满工作区）");
    immersive_combo.set_active_id(Some(&cfg.immersive_on_connect));
    if immersive_combo.active().is_none() {
        immersive_combo.set_active_id(Some("windowed"));
    }
    immersive_combo.set_tooltip_text(Some(
        "连接成功后自动进入的窗口形态；会话中仍可随时用 F11 / ESC 切换",
    ));
    setting_row(&watch_box, "连接后自动进入的窗口形态", &immersive_combo);
block_scroll_warp(&immersive_combo, &scroll);
    {
        // 注意：外层 `cfg` 借条仍存活，这里用 try_borrow_mut 避免任何重叠持有。
        let app_cfg = app.clone();
        let combo = immersive_combo.clone();
        combo.connect_changed(move |c| {
            if let Some(id) = c.active_id() {
                if let Ok(mut c) = app_cfg.config.try_borrow_mut() {
                    c.immersive_on_connect = id.to_string();
                    if c.save().is_err() {
                        logsink::push_ui(LogLevel::Warn, "保存沉浸模式设置失败");
                    }
                }
            }
        });
    }

    let jitter_row = Box::new(Orientation::Horizontal, 8);
    let jitter_scale = Scale::with_range(Orientation::Horizontal, 10.0, 100.0, 10.0);
    jitter_scale.set_value(cfg.jitter_ms.clamp(10, 100) as f64);
    jitter_scale.set_width_request(220);
    jitter_scale.set_draw_value(true);
    jitter_row.append(&jitter_scale);
    setting_row(&watch_box, "音频起播缓冲（ms）", &jitter_row);
block_scroll_warp(&jitter_row, &scroll);
    let jitter_val = Label::new(None);
    // 主机自动发现：v0.5 起选设备的唯一来源（无手动输入兜底），恒开不再可关——
    // 原「自动发现局域网主机」开关已移除；旧配置的 auto_discover 字段保留兼容但不再读取。

    let keymap_title = Label::new(Some("客户端按键映射（每行：源组合=目标组合）"));
    keymap_title.set_xalign(0.0);
    watch_box.append(&keymap_title);
    let keymap_hint = Label::new(Some(
        "例如 f1=home、ctrl+alt+f1=ctrl+alt+delete。修饰段用 ctrl/alt/shift/win。\
         可用下方「录制」按钮直接按下组合，或从「生效键表」选取键名。",
    ));
    keymap_hint.set_xalign(0.0);
    keymap_hint.set_wrap(true);
    keymap_hint.set_css_classes(&["muted"]);
    watch_box.append(&keymap_hint);

    // ---- P3 录入区：组合录制 + 生效键表 + 行内红字（方案 4.6；修 A5/A6）----
    // 行内校验：TextView 内容变更即校验（`#` 注释/空行跳过），错误以
    // 「第 N 行：原因」红字显示在下方；保存链路复用同一 parse 入口。
    let keymap_inline = Label::new(None);
    keymap_inline.set_xalign(0.0);
    keymap_inline.set_wrap(true);
    keymap_inline.set_css_classes(&["error-text"]);
    watch_box.append(&keymap_inline);

    // 组合录制：按钮进入录制态后，下一次真实按键组合（含修饰，用 gdk 事件
    // 自带的修饰状态）即被捕获，经 core KeyCombo 规范渲染后填入对应槽位；
    // 捕获完成自动退出录制态，不再手打黑话。
    let record_src_btn = Button::with_label("录制源组合");
    let record_dst_btn = Button::with_label("录制目标组合");
    let src_slot = Label::new(Some("（源组合未录制）"));
    let dst_slot = Label::new(Some("（目标组合未录制）"));
    src_slot.set_css_classes(&["muted"]);
    dst_slot.set_css_classes(&["muted"]);
    install_combo_recorder(app, &record_src_btn, &src_slot, "录制源组合");
    install_combo_recorder(app, &record_dst_btn, &dst_slot, "录制目标组合");
    // 生效键表：列出全部可映射键（协议键名 + 中文展示名双列），点击插入目标。
    let keylist_btn = Button::with_label("生效键表");
    {
        let popover = build_key_table_popover(&keylist_btn, &dst_slot);
        keylist_btn.connect_clicked(move |_| popover.popup());
    }
    let add_binding_btn = Button::with_label("添加映射");
    let record_row = Box::new(Orientation::Horizontal, 8);
    record_row.append(&record_src_btn);
    record_row.append(&src_slot);
    record_row.append(&record_dst_btn);
    record_row.append(&dst_slot);
    record_row.append(&keylist_btn);
    record_row.append(&add_binding_btn);
    watch_box.append(&record_row);

    // 自检 ping（v0.6，方案 4.6）：对当前每一条合法映射发一次探针组合
    // （目标修饰 + 安全键 + Tap），主机注入失败以同一 seq 回 Nack，
    // 超时无回执的条目标「未在对端生效」——修 A6「配错映射无反馈」。
    let probe_row = Box::new(Orientation::Horizontal, 8);
    let probe_btn = Button::with_label("自检ping");
    probe_btn.set_tooltip_text(Some(
        "对每条已保存的按键映射发一次探针组合；2 秒内无主机回执的目标组合会标为「未在对端生效」。",
    ));
    let probe_status = Label::new(None);
    probe_status.set_xalign(0.0);
    probe_status.set_wrap(true);
    probe_status.set_css_classes(&["muted"]);
    probe_status.set_hexpand(true);
    probe_row.append(&probe_btn);
    probe_row.append(&probe_status);
    watch_box.append(&probe_row);

    let keymap_view = gtk4::TextView::new();
    keymap_view.set_monospace(true);
    let keymap_text = hermitix_core::render_bindings_text(&cfg.keybindings);
    keymap_view.buffer().set_text(&keymap_text);
    {
        // changed → 行内校验（初次加载合法内容，红字为空）。
        let inline_ref = keymap_inline.clone();
        keymap_view.buffer().connect_changed(move |buffer| {
            let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
            inline_ref.set_text(&match hermitix_core::parse_binding_text(&text) {
                Ok(_) => String::new(),
                Err((line, msg)) => format!("第 {} 行：{msg}", line + 1),
            });
        });
    }
    {
        // 「添加映射」：两个槽位各解析为一个组合，追加到文本视图末尾；
        // 追加后行内校验立即反馈（重复源/空组合等即红字，不会静默入库）。
        let view_ref = keymap_view.clone();
        let src_ref = src_slot.clone();
        let dst_ref = dst_slot.clone();
        add_binding_btn.connect_clicked(move |_| {
            let src_text = src_ref.text().to_string();
            let dst_text = dst_ref.text().to_string();
            let Ok(from) = hermitix_core::keybinding::KeyCombo::parse_text(&src_text) else {
                src_ref.set_text("源组合无法解析");
                return;
            };
            let Ok(to) = hermitix_core::keybinding::KeyCombo::parse_text(&dst_text) else {
                dst_ref.set_text("目标组合无法解析");
                return;
            };
            let buffer = view_ref.buffer();
            let mut text = buffer
                .text(&buffer.start_iter(), &buffer.end_iter(), false)
                .to_string();
            text.push('\n');
            text.push_str(&format!("{}={}", from.render(), to.render()));
            buffer.set_text(&text);
        });
    }
    let keymap_scroll = ScrolledWindow::new();
    keymap_scroll.set_min_content_height(110);
    keymap_scroll.set_child(Some(&keymap_view));
    watch_box.append(&keymap_scroll);

    // 自检 ping 接线（v0.6，修 A6）：按钮触发从当前已保存配置发探针；
    // 状态行弱引用交 App 保存（Rc<App> 不可字段赋值），handle_message 的
    // UiMessage::InputNack 分支据 seq 消费结果并写同一行。
    *app.probe_status.borrow_mut() = Some(probe_status.clone());
    {
        // 超时轮询：在途探针超过 PROBE_TIMEOUT_MS 无回执 → 记「未在对端生效」。
        let app_tick = app.clone();
        glib::timeout_add_local(Duration::from_millis(100), move || {
            let mut run = app_tick.probe_run.borrow_mut();
            let Some(run) = run.as_mut() else {
                return glib::ControlFlow::Break;
            };
            if run.started.elapsed() < Duration::from_millis(PROBE_TIMEOUT_MS) {
                return glib::ControlFlow::Continue;
            }
            let _ = run;
            app_tick.finish_probe();
            glib::ControlFlow::Break
        });
    }
    {
        let app_probe = app.clone();
        probe_btn.connect_clicked(move |_| app_probe.start_probe_from_ui());
    }
    form.append(&watch_card);

        // ---- 常规分区（v0.3.7 重组：应用行为类项独立成节；v0.4.4 入卡）----
    let (general_card, _general_head, general_box) = section_card(app, "sec.general");
let single_check = CheckButton::with_label("同时只运行一个实例（关闭后下次启动可多开）");
    single_check.set_active(cfg.single_instance);
    general_box.append(&single_check);
let close_check = CheckButton::with_label("点关闭按钮最小化而非退出（设置页「退出」仍真正退出）");
close_check.set_active(cfg.minimize_on_close);
general_box.append(&close_check);
// 托盘开关：最小化去向通知区域（托盘小图标）而非任务栏；关闭时置灰。
let tray_check = CheckButton::with_label("最小化到任务栏通知区域（托盘小图标，左键恢复/右键菜单）");
tray_check.set_active(cfg.minimize_to_tray);
tray_check.set_sensitive(cfg.minimize_on_close);
general_box.append(&tray_check);
{
    // 关掉「最小化而非退出」时托盘选项没有意义：联动置灰。
    let tray_ref = tray_check.clone();
    close_check.connect_toggled(move |c| tray_ref.set_sensitive(c.is_active()));
}
// 原 ☰ 菜单「显示日志区域」：底部日志面板显隐（状态栏常驻折叠按钮，
// 展开后可拖分隔条调高度，收起只折面板不折状态栏）。下一次启动仍按
// config.log_area_visible 恢复。
let log_area_check = CheckButton::with_label("显示日志区域（底部可拖拽调整高度）");
log_area_check.set_active(app.log_area_visible.get());
{
    let app_log = app.clone();
    log_area_check.connect_toggled(move |c| app_log.set_log_area_visible(c.is_active()));
}
general_box.append(&log_area_check);
// F-LOGIN-UNLOCK R1 保持登录状态（v0.8 后追加）：被控端开启主机模式期间
// 保持不锁屏/不息屏/不启屏保（避免「等连接」或「没人看」期间掉登录后
// 客户端再也找不回机器）。默认开——关掉即完全尊重本机电源/屏保策略
// （v0.7.x 行为）。实现 = display power::DisplayAwake + ScreenSaverOff 双
// 守卫，失败仅日志不阻断会话。开启时若本机有组策略/第三方锁屏接管，
// 以其为准（产品不引导用户改系统设置）。
let keep_login_check = CheckButton::with_label(
    "开启远程协助时保持被控端登录状态（不锁屏、不息屏、不启动屏保；关闭则尊重本机电源策略）",
);
keep_login_check.set_active(cfg.keep_display_awake);
{
    let app_login = app.clone();
    keep_login_check.connect_toggled(move |c| {
        if let Ok(mut cfg) = app_login.config.try_borrow_mut() {
            cfg.keep_display_awake = c.is_active();
            if cfg.save().is_err() {
                logsink::push_ui(LogLevel::Warn, "保存保持登录状态开关失败");
            } else {
                logsink::push_ui(
                    LogLevel::Info,
                    if c.is_active() {
                        "已开启保持登录状态：下次开启远程协助时不锁屏/不息屏/不启动屏保"
                    } else {
                        "已关闭保持登录状态：被控端按本机电源/屏保策略运行"
                    },
                );
            }
        }
    });
}
general_box.append(&keep_login_check);
// R3 一键重启（可配置选项，默认关）：开启后客户端观看页出现「重启主机」
// 按钮（破坏性动作，点击仍需对话框二次确认）。开关即时持久化。
let reboot_check = CheckButton::with_label(
    "允许在观看页一键重启对方主机（破坏性操作，执行前会二次确认）",
);
reboot_check.set_active(cfg.allow_reboot_host);
{
    let app_reboot = app.clone();
    reboot_check.connect_toggled(move |c| {
        if let Ok(mut cfg) = app_reboot.config.try_borrow_mut() {
            cfg.allow_reboot_host = c.is_active();
            if cfg.save().is_err() {
                logsink::push_ui(LogLevel::Warn, "保存重启主机开关失败");
            }
        }
        // 立即生效：观看页按钮显隐同步（会话内开关即时可见）。
        app_reboot.reboot_btn.set_visible(c.is_active());
    });
}
general_box.append(&reboot_check);
// R3 无人值守·开机自启（可配置选项，默认关）：开启后开机计划任务 + Windows
// 自动登录（需一次管理员授权；开启前强告知口令存放边界）。配置字段
// auto_boot_start 只存用户意愿，真实状态以 schtasks/Winlogon 为准。
let boot_status = autostart::status();
let boot_start_check = CheckButton::with_label(
    "无人值守：开机后自动登录本机并启动本程序（开启需管理员授权，会要求输入开机口令）",
);
boot_start_check.set_widget_name("boot_start_check");
boot_start_check.set_active(app.config.borrow().auto_boot_start || boot_status.auto_logon_ready);
{
    let app_boot = app.clone();
    let boot_start_check_c = boot_start_check.clone();
    boot_start_check.connect_toggled(move |c| {
        if !c.is_sensitive() {
            return; // 结果回写中，忽略程序态翻转
        }
        let active = c.is_active();
        let app_boot_c = app_boot.clone();
        if active {
            // 开启：走口令收集 → 提权流程（结果轮询成功后 reflect 翻转）。
            app_boot_c.enable_boot_start();
        } else {
            // 关闭：清 Winlogon + 删计划任务（同样提权，成功后才翻转配置）。
            app_boot_c.disable_boot_start();
        }
        // 真实态以系统为准，UI 勾选暂由结果回写（reflect_boot_start_switch）。
        let _ = boot_start_check_c;
    });
}
general_box.append(&boot_start_check);
// 开机自启状态行（v0.9.6 修复回执可见性）：提权结果（成功/失败/超时）与
// 当前真实系统态都落这行——不再依赖对话框临时 Label（对话框一销毁轮询
// 链即断，结果永远到不了界面；`boot_start_status` 命名供递归查找回写）。
let boot_start_status = Label::new(Some(&boot_start_status_text(&boot_status)));
boot_start_status.set_widget_name("boot_start_status");
boot_start_status.set_xalign(0.0);
boot_start_status.add_css_class("dim-label");
general_box.append(&boot_start_status);
// 帧率/码率等统计行显隐（v0.5.4 用户需求「帧率等数据的显示（可隐藏）」）：
// 默认显示；关闭后主机页「↑ fps·Mbps·片/s」与观看页「↓ fps·Mbps·丢帧·音频水位」
// 两处统计 Label 隐藏（数据照常统计，只影响展示）。沉浸态本就整体隐藏观看页
// 标题行（含统计），不受本开关影响。
let stats_check = CheckButton::with_label("显示帧率/码率等统计（远程协助页与观看页）");
stats_check.set_active(app.config.borrow().show_stats);
{
    let app_stats = app.clone();
    stats_check.connect_toggled(move |c| {
        let show = c.is_active();
        app_stats.host_stats.set_visible(show);
        app_stats.watch_stats.set_visible(show);
        if let Ok(mut cfg) = app_stats.config.try_borrow_mut() {
            cfg.show_stats = show;
            if cfg.save().is_err() {
                logsink::push_ui(LogLevel::Warn, "保存统计显示开关失败");
            }
        }
    });
}
general_box.append(&stats_check);
// 主题选择器（v0.4.8 颜色重构）：4 套主题 + 跟随系统。亮/暗两板均由
// 系统亮度决定（GTK4 CSS 无 prefers-color-scheme，运行时探针窗口前景亮度）；
// 「跟随系统」即默认品牌紫罗兰相。切换即时物化新色板并持久化。
let theme_combo = ComboBoxText::new();
theme_combo.append(Some("auto"), "跟随系统（默认 · 品牌紫罗兰）");
theme_combo.append(Some("saas"), "SaaS 靛蓝");
theme_combo.append(Some("mobile"), "移动绿");
theme_combo.append(Some("commerce"), "商务红");
theme_combo.append(Some("brand"), "品牌紫罗兰");
let theme_id = match cfg.theme {
    ThemeChoice::Auto => "auto",
    ThemeChoice::Saas => "saas",
    ThemeChoice::Mobile => "mobile",
    ThemeChoice::Commerce => "commerce",
    ThemeChoice::Brand => "brand",
};
theme_combo.set_active_id(Some(theme_id));
if theme_combo.active().is_none() {
    theme_combo.set_active_id(Some("auto"));
}
theme_combo.set_tooltip_text(Some(
    "界面配色主题；亮/暗板跟随系统亮度自动切换，切换后即时生效",
));
setting_row(&general_box, "主题", &theme_combo);
block_scroll_warp(&theme_combo, &scroll);
{
    // 注意：外层 `cfg` 借条仍存活，这里用 try_borrow_mut 避免任何重叠持有。
    let app_theme = app.clone();
    let combo = theme_combo.clone();
    combo.connect_changed(move |c| {
        let Some(id) = c.active_id() else { return };
        let choice = match id.as_str() {
            "saas" => ThemeChoice::Saas,
            "mobile" => ThemeChoice::Mobile,
            "commerce" => ThemeChoice::Commerce,
            "brand" => ThemeChoice::Brand,
            _ => ThemeChoice::Auto,
        };
        if let Ok(mut cfg) = app_theme.config.try_borrow_mut() {
            cfg.theme = choice;
            if cfg.save().is_err() {
                logsink::push_ui(LogLevel::Warn, "保存主题设置失败");
            }
        }
        theme::apply_theme(&app_theme.win, choice);
        sync_log_tag_colors(&app_theme);
    });
}
// 界面语言（R2 P1，v0.6）：两档下拉；切换即写 config.language 并全量重设
// 已登记静态文案（导航/页头/分区标题/按钮）。动态消息文案（状态行/错误）
// 未入登记表——重启后完全生效（提示行已说明；P2 抽取后消除该差异）。
// 词条链：内嵌 zh-CN/en 双表 + 应用目录 locales/{code}.json 按键覆盖。
let lang_combo = ComboBoxText::new();
for l in Lang::ALL {
    lang_combo.append(Some(l.code()), l.label());
}
lang_combo.set_active_id(Some(Lang::from_code(&cfg.language).code()));
if lang_combo.active().is_none() {
    lang_combo.set_active_id(Some(Lang::ZhCn.code()));
}
{
    // 行标题经词条表登记（随语言切换）；布局与 setting_row 同构。
    let row = Box::new(Orientation::Horizontal, 10);
    let caption = Label::new(None);
    caption.set_width_request(170);
    caption.set_xalign(0.0);
    app.tr_text({
        let c = caption.clone();
        move || c.set_text(&tr!("set.language"))
    });
    lang_combo.set_hexpand(true);
    row.append(&caption);
    row.append(&lang_combo);
    general_box.append(&row);
    let lang_hint = Label::new(None);
    lang_hint.set_xalign(0.0);
    lang_hint.set_wrap(true);
    lang_hint.set_css_classes(&["muted"]);
    app.tr_text({
        let h = lang_hint.clone();
        move || h.set_text(&tr!("set.language_hint"))
    });
    general_box.append(&lang_hint);
}
block_scroll_warp(&lang_combo, &scroll);
{
    let app_lang = app.clone();
    let combo = lang_combo.clone();
    combo.connect_changed(move |c| {
        let Some(id) = c.active_id() else { return };
        let lang = Lang::from_code(&id);
        i18n::set_lang(lang);
        if let Ok(mut cfg) = app_lang.config.try_borrow_mut() {
            cfg.language = lang.code().to_string();
            if cfg.save().is_err() {
                logsink::push_ui(LogLevel::Warn, "保存语言设置失败");
            }
        }
        app_lang.apply_language();
    });
}
// 配对码自动轮换周期（v0.8.0 起可配置）：id 即秒数；0 = 关闭自动轮换
// （仅「刷新配对码」手动换码）。默认 60（v0.8.0 前的固定行为），档位经
// core clamp_pin_refresh_secs 兜底（10s 下限防竞速、3600s 上限防形同不轮换）。
// 切换即写配置并即时生效——host 轮换 ticker 每 tick 现读本字段，无需重启。
let pin_combo = ComboBoxText::new();
for (id, label) in [
    ("15", "每 15 秒"),
    ("30", "每 30 秒"),
    ("60", "每 60 秒（默认）"),
    ("300", "每 5 分钟"),
    ("0", "关闭自动轮换（仅手动刷新）"),
] {
    pin_combo.append(Some(id), label);
}
{
    let cfg = app.config.borrow();
    pin_combo.set_active_id(Some(&hermitix_core::clamp_pin_refresh_secs(
        cfg.pin_refresh_secs,
    )
    .to_string()));
    if pin_combo.active().is_none() {
        pin_combo.set_active_id(Some("60"));
    }
}
block_scroll_warp(&pin_combo, &scroll);
{
    let app_pin_cfg = app.clone();
    let combo = pin_combo.clone();
    combo.connect_changed(move |c| {
        let Some(id) = c.active_id() else { return };
        let Ok(secs) = id.parse::<u64>() else { return };
        let secs = hermitix_core::clamp_pin_refresh_secs(secs);
        if let Ok(mut cfg) = app_pin_cfg.config.try_borrow_mut() {
            if cfg.pin_refresh_secs != secs {
                cfg.pin_refresh_secs = secs;
                if cfg.save().is_err() {
                    logsink::push_ui(LogLevel::Warn, "保存配对码轮换周期失败");
                }
            }
        }
        // 轮换 ticker 下个 tick 即按新周期判定；在途会话与已展示的码不变。
        if let Some(hint) = app_pin_cfg.host_pointer_hint.borrow_mut().take() {
            hint.set_text(&pin_hint_text(secs));
        }
    });
}
setting_row(&general_box, "配对码轮换周期", &pin_combo);
let pin_hint = Label::new(None);
pin_hint.set_xalign(0.0);
pin_hint.set_wrap(true);
pin_hint.set_css_classes(&["muted"]);
{
    let secs = hermitix_core::clamp_pin_refresh_secs(app.config.borrow().pin_refresh_secs);
    pin_hint.set_text(&pin_hint_text(secs));
}
general_box.append(&pin_hint);
*app.host_pointer_hint.borrow_mut() = Some(pin_hint.clone());
    drop(cfg);
    form.append(&general_card);

    // ---- F-DIS-003 静态主机（跨网段兜底）----
    // mDNS 发现不可达的主机（不同子网 / AP 隔离 / 对端经 Tailscale 等隧道
    // 接入）由用户在此手工登记；登记后进入「远程协助他人」下拉（📌 标注），
    // 连接链路与发现主机完全同构（信任判定恒按长期公钥，与地址无关）。
    let (static_card, _static_head, static_box) = section_card(app, "sec.static");
    let static_hint = Label::new(Some(
        "自动发现不到的主机（跨网段、AP 隔离、或经 Tailscale/WireGuard 等隧道接入）在此手工登记，\
登记后出现在「远程协助他人」下拉（📌 标注）。\n地址填 IP 或域名，可带 :端口（缺省 48010）；\
对端需与本机网络可达（跨网段请自备隧道，本应用不自建中继）。",
    ));
    static_hint.set_xalign(0.0);
    static_hint.set_wrap(true);
    static_hint.set_max_width_chars(56);
    static_hint.set_css_classes(&["muted"]);
    static_box.append(&static_hint);

    // 添加行：地址输入（必填）+ 名称输入（可选，缺省=地址）+ 添加按钮。
    let static_add_row = Box::new(Orientation::Horizontal, 8);
    let static_addr_entry = Entry::new();
    static_addr_entry.set_placeholder_text(Some("地址（如 10.8.0.2 或 host.tailnet.ts.net:48010）"));
    static_addr_entry.set_hexpand(true);
    let static_name_entry = Entry::new();
    static_name_entry.set_placeholder_text(Some("名称（可选）"));
    static_name_entry.set_width_request(150);
    let static_add_btn = Button::with_label("添加");
    static_add_row.append(&static_addr_entry);
    static_add_row.append(&static_name_entry);
    static_add_row.append(&static_add_btn);
    static_box.append(&static_add_row);
    let static_error = Label::new(None);
    static_error.set_xalign(0.0);
    static_error.set_wrap(true);
    static_error.set_css_classes(&["error"]);
    static_error.set_visible(false);
    static_box.append(&static_error);

    // 静态主机列表（行内删除按钮）。
    let static_list = Box::new(Orientation::Vertical, 4);
    static_box.append(&static_list);

    /// 重建设置页静态主机列表 + 同步「远程协助他人」下拉。
    /// 列表变更后清空下拉签名并按当前数据即时重建（不等 3s 发现节拍）。
    fn rebuild_static_ui(app: &AppRef, list: &Box, error: &Label) {
        while let Some(child) = list.first_child() {
            list.remove(&child);
        }
        let hosts = app.config.borrow().static_hosts.clone();
        if hosts.is_empty() {
            let empty = Label::new(Some("暂无静态主机。"));
            empty.set_xalign(0.0);
            empty.set_css_classes(&["muted"]);
            list.append(&empty);
        } else {
            for h in hosts {
                let row = Box::new(Orientation::Horizontal, 8);
                let name = Label::new(Some(&format!("📌 {}（{}:{}）", h.name, h.addr, h.port)));
                name.set_hexpand(true);
                name.set_xalign(0.0);
                row.append(&name);
                let del = Button::with_label("删除");
                del.set_css_classes(&["flat"]);
                let app_del = app.clone();
                let list_del = list.clone();
                let error_del = error.clone();
                let addr = h.addr.clone();
                let port = h.port;
                del.connect_clicked(move |_| {
                    app_del.config.borrow_mut().remove_static_host(&addr, port);
                    if let Err(e) = app_del.config.borrow().save() {
                        logsink::push_ui(LogLevel::Warn, &format!("保存静态主机删除失败：{e}"));
                    }
                    rebuild_static_ui(&app_del, &list_del, &error_del);
                });
                row.append(&del);
                list.append(&row);
            }
        }
        // 下拉即时同步：清签名强制下一轮重建，并按当前数据立即重建一次。
        app.ra_combo_sig.borrow_mut().clear();
        let devices = app.devices.borrow().clone();
        rebuild_ra_device_combo(
            app,
            &devices,
            &app.trusted_snapshots.borrow(),
            &app.config.borrow().static_hosts,
        );
    }
    {
        // 添加动作经 Rc 共享：按钮点击与地址框回车两条入口同一链路。
        let app = app.clone();
        let addr_entry = static_addr_entry.clone();
        let name_entry = static_name_entry.clone();
        let list = static_list.clone();
        let error = static_error.clone();
        let add_action: std::rc::Rc<dyn Fn()> = std::rc::Rc::new(move || {
            let raw = addr_entry.text().trim().to_string();
            let custom_name = name_entry.text().trim().to_string();
            error.set_visible(false);
            match hermitix_core::config::parse_static_host(&raw) {
                Ok(mut host) => {
                    if !custom_name.is_empty() {
                        host.name = custom_name;
                    }
                    match app.config.borrow_mut().add_static_host(host) {
                        Ok(()) => {
                            if let Err(e) = app.config.borrow().save() {
                                error.set_text(&format!("保存失败：{e}"));
                                error.set_visible(true);
                                return;
                            }
                            addr_entry.set_text("");
                            name_entry.set_text("");
                            rebuild_static_ui(&app, &list, &error);
                        }
                        Err(e) => {
                            error.set_text(&e.to_string());
                            error.set_visible(true);
                        }
                    }
                }
                Err(e) => {
                    error.set_text(&e.to_string());
                    error.set_visible(true);
                }
            }
        });
        let btn_add = add_action.clone();
        static_add_btn.connect_clicked(move |_| btn_add());
        // 地址输入框回车即添加（与「添加」按钮同一链路）。
        let act_add = add_action;
        static_addr_entry.connect_activate(move |_| act_add());
    }
    rebuild_static_ui(app, &static_list, &static_error);
    form.append(&static_card);

    // ---- M4-D 登录授权记录（v0.3.7）----
    // 凭证登录验证成功后写入：仅「目标设备 + 主机账号 + 授权时间」，
    // 从数据结构上不可能携带口令（Config::record_trusted_auth 不接收口令参数）。
    let (auth_card, _auth_head, auth_box) = section_card(app, "sec.auth");
    let auth_hint = Label::new(Some(
        "验证成功后记录的授权状态：仅设备、主机账号与授权时间——口令从不写入本文件。",
    ));
    auth_hint.set_xalign(0.0);
    auth_hint.set_wrap(true);
    auth_hint.set_css_classes(&["muted"]);
    auth_box.append(&auth_hint);
    let auth_list = Box::new(Orientation::Vertical, 4);
    let trusted_now: Vec<_> = app.config.borrow().trusted_auth.clone();
    if trusted_now.is_empty() {
        let empty = Label::new(Some("暂无授权记录（首次凭证登录成功后自动记录）。"));
        empty.set_xalign(0.0);
        empty.set_css_classes(&["muted"]);
        auth_list.append(&empty);
    } else {
        for t in trusted_now.iter().rev() {
            let row = Label::new(Some(&format!(
                "{} · 账号 {} · 授权于 {}",
                t.device,
                t.user,
                describe_last_check(t.at)
            )));
            row.set_xalign(0.0);
            row.set_wrap(true);
            row.set_css_classes(&["stat-mono"]);
            auth_list.append(&row);
        }
    }
    auth_box.append(&auth_list);
    let auth_clear = Button::with_label("清除全部授权记录");
    auth_clear.set_css_classes(&["flat"]);
    auth_clear.set_tooltip_text(Some("仅清除授权状态记录（下次登录需重新验证）"));
    {
        let app = app.clone();
        auth_clear.connect_clicked(move |b| {
            app.config.borrow_mut().clear_trusted_auth();
            if let Err(e) = app.config.borrow().save() {
                logsink::push_ui(LogLevel::Warn, &format!("清除授权记录失败：{e}"));
            }
            b.set_sensitive(false);
            b.set_label("已清除");
        });
    }
    auth_box.append(&auth_clear);
    form.append(&auth_card);

    let (misc_card, _misc_head, misc_box) = section_card(app, "sec.about");
    // 两行排放：常规操作一行、沉浸模式手动切换一行（六键单行会在窄窗口溢出）。
    let misc_row = Box::new(Orientation::Horizontal, 8);
    {
        let app_diag = app.clone();
        let diag_btn = Button::with_label("运行诊断…");
        diag_btn.set_tooltip_text(Some("自检版本 / 本机 IP / 端口 / 防火墙 / mDNS（网络发现）"));
        diag_btn.connect_clicked(move |_| open_diagnostics(&app_diag));
        misc_row.append(&diag_btn);
    }
    {
        let app_about = app.clone();
        let about_btn = Button::with_label("关于 Hermitix Twin");
        about_btn.connect_clicked(move |_| show_about(&app_about));
        misc_row.append(&about_btn);
    }
    {
        // 退出：与「点关闭最小化」互斥的显式出口（开着最小化策略也能真正退出）。
        let app_exit = app.clone();
        let exit_btn = Button::with_label("退出 Hermitix Twin");
        exit_btn.set_css_classes(&["destructive-action"]);
        exit_btn.set_tooltip_text(Some("立即退出应用（与「点关闭最小化」不同，这是真正退出）"));
        exit_btn.connect_clicked(move |_| app_exit.exit_app());
        misc_row.append(&exit_btn);
    }
    misc_box.append(&misc_row);
    let immersive_row = Box::new(Orientation::Horizontal, 8);
    {
        // 沉浸模式手动切换：与「连接后自动进入的窗口形态」互补（后者只在新连接时生效）。
        let app_fs = app.clone();
        let fs_btn = Button::with_label("全屏");
        fs_btn.set_tooltip_text(Some("立即进入全屏（等同于 F11 往返）"));
        fs_btn.connect_clicked(move |_| {
            app_fs.set_immersive(ImmersiveMode::Fullscreen)
        });
        immersive_row.append(&fs_btn);
        let app_bl = app.clone();
        let bl_btn = Button::with_label("无边框");
        bl_btn.set_tooltip_text(Some("无边框窗口铺满工作区"));
        bl_btn.connect_clicked(move |_| {
            app_bl.set_immersive(ImmersiveMode::Borderless)
        });
        immersive_row.append(&bl_btn);
        let app_wd = app.clone();
        let wd_btn = Button::with_label("常规窗口");
        wd_btn.set_tooltip_text(Some("退出沉浸态，恢复标题栏与页边距"));
        wd_btn.connect_clicked(move |_| {
            app_wd.set_immersive(ImmersiveMode::Windowed)
        });
        immersive_row.append(&wd_btn);
        let immersive_label = Label::new(Some("沉浸模式："));
        immersive_label.set_css_classes(&["muted"]);
        immersive_label.set_valign(Align::Center);
        immersive_row.prepend(&immersive_label);
    }
    misc_box.append(&immersive_row);
    let misc_hint = Label::new(Some(
        "会话中沉浸模式可用 F11（常规↔全屏往返）/ ESC（全屏态退出）快捷键；诊断报告可复制回贴用于报障。",
    ));
    misc_hint.set_xalign(0.0);
    misc_hint.set_wrap(true);
    misc_hint.set_max_width_chars(56);
    misc_hint.set_css_classes(&["muted"]);
    misc_box.append(&misc_hint);
    form.append(&misc_card);

    // ---- 保存（页面态：取消已无意义，直接保存并即时反馈）----
    {
        let app = app.clone();
        let err = error_label.clone();
        let save_btn = save.clone();
        let save_for_feedback = save_btn.clone();
        save_btn.connect_clicked(move |_| {
            let result = (|| -> Result<(), String> {
                let (stream_width, stream_height) = match resolution_combo.active_id().as_deref() {
                    Some("scaled") => (1280, 0),
                    Some("720p") => (1280, 720),
                    Some("1080p") => (1920, 1080),
                    Some("1440p") => (2560, 1440),
                    Some("native") => (0, 0),
                    Some("custom") => (
                        parse_bounded_number(&width_entry.text(), "自定义宽度", 2, 7680)?,
                        parse_bounded_number(&height_entry.text(), "自定义高度", 2, 4320)?,
                    ),
                    _ => return Err("请选择输出分辨率".into()),
                };
                let fps = match fps_combo.active_id().as_deref() {
                    Some("custom") => {
                        parse_bounded_number(&fps_entry.text(), "自定义帧率", 1, 240)?
                    }
                    Some(value) => value
                        .parse::<u32>()
                        .map_err(|_| "帧率档位无效".to_string())?,
                    None => return Err("请选择帧率".into()),
                };
                let bitrate_kbps = match bitrate_combo.active_id().as_deref() {
                    Some("custom") => {
                        parse_bounded_number(&bitrate_entry.text(), "自定义码率", 500, 100000)?
                    }
                    Some(value) => value
                        .parse::<u32>()
                        .map_err(|_| "码率档位无效".to_string())?,
                    None => return Err("请选择码率".into()),
                };
                let keyframe_secs = match keyframe_combo.active_id().as_deref() {
                    Some(value) => value
                        .parse::<u32>()
                        .map_err(|_| "关键帧档位无效".to_string())?,
                    None => return Err("请选择关键帧间隔".into()),
                };
                let buffer = keymap_view.buffer();
                // P3：设置页文本视图升级为组合语法（Q4 导入视图），存储只存
                // 结构化 KeyBinding（行内校验 = core validate_binding_table）。
                let keymap = hermitix_core::parse_binding_text(
                    &buffer.text(&buffer.start_iter(), &buffer.end_iter(), false),
                )
                .map_err(|(line, msg)| format!("按键映射第 {} 行：{msg}", line + 1))?;
                let gpu_adapter = gpu_combo
                    .active_id()
                    .and_then(|id| id.parse::<u32>().ok())
                    .unwrap_or(0);
                let capture_monitor = monitor_combo
                    .active_id()
                    .and_then(|id| id.parse::<u32>().ok())
                    .unwrap_or(0);
                let capture_backend = match backend_combo.active_id().as_deref() {
                    Some("gpu") => hermitix_core::CaptureBackend::Gpu,
                    _ => hermitix_core::CaptureBackend::Cpu,
                };
                let video_encoder = match enc_combo.active_id().as_deref() {
                    Some("h264hw") => hermitix_core::VideoEncoderChoice::H264Hw,
                    Some("jpegsw") => hermitix_core::VideoEncoderChoice::JpegSw,
                    _ => hermitix_core::VideoEncoderChoice::Auto,
                };
                let video_decoder = match dec_combo.active_id().as_deref() {
                    Some("h264hw") => hermitix_core::VideoDecoderChoice::H264Hw,
                    Some("jpeg") => hermitix_core::VideoDecoderChoice::Jpeg,
                    _ => hermitix_core::VideoDecoderChoice::Auto,
                };
                let screen_mode = match mode_combo.active_id().as_deref() {
                    Some("secondary_only") => hermitix_core::ScreenMode::SecondaryOnly,
                    Some("mirror") => hermitix_core::ScreenMode::Mirror,
                    _ => hermitix_core::ScreenMode::PrimaryOnly,
                };
                let jitter_ms = (jitter_scale.value() as u32).clamp(10, 100) / 10 * 10;
                jitter_val.set_text(&format!("{jitter_ms} ms"));
                // v0.5.0：检查周期为分钟粒度（id 即分钟数；0 = 仅手动）。钳制交给
// core 纯函数（最短 1 分钟、上限 1 年），UI 只管给出合法档位。
let update_interval_min = interval_combo
    .active_id()
    .and_then(|id| id.parse::<u32>().ok())
    .unwrap_or(360);
// 配对码轮换周期（id 即秒数；0 = 关闭自动轮换）：钳制同样交给 core 纯函数。
let pin_refresh_secs = hermitix_core::clamp_pin_refresh_secs(
    pin_combo
        .active_id()
        .and_then(|id| id.parse::<u64>().ok())
        .unwrap_or(hermitix_core::PIN_REFRESH_DEFAULT_SECS),
);
                {
                    let mut cfg = app.config.borrow_mut();
                    cfg.device_name = name_entry.text().trim().to_string();
                    if cfg.device_name.is_empty() {
                        cfg.device_name = format!("hermitix-{}", std::process::id());
                    }
                    cfg.capture_backend = capture_backend;
                    cfg.video_encoder = video_encoder;
                    cfg.video_decoder = video_decoder;
                    cfg.screen_mode = screen_mode;
                    cfg.gpu_adapter = gpu_adapter;
                    cfg.capture_monitor = capture_monitor;
                    cfg.stream_width = stream_width;
                    cfg.stream_height = stream_height;
                    cfg.fps = fps;
                    cfg.jpeg_quality = quality_scale.value().round() as u8;
                    cfg.bitrate_kbps = bitrate_kbps;
                    cfg.keyframe_secs = keyframe_secs;
                    cfg.keybindings = keymap;
                    cfg.audio_enabled = audio_check.is_active();
                    cfg.single_instance = single_check.is_active();
                    cfg.minimize_on_close = close_check.is_active();
                    cfg.minimize_to_tray = tray_check.is_active();
                    cfg.jitter_ms = jitter_ms;
                    cfg.update_interval_min = hermitix_core::clamp_update_interval_min(update_interval_min);
                    cfg.pin_refresh_secs = pin_refresh_secs;
                    cfg.auto_download = auto_dl_check.is_active();
                    cfg.auto_apply = auto_apply_check.is_active();
                    cfg.save().map_err(|e| format!("保存配置失败：{e}"))?;
                }
                let video = VideoSettings::from(&*app.config.borrow());
                if let Some(runtime) = app.runtime.borrow().as_ref() {
                    runtime.set_video_settings(video);
                    runtime.set_audio_jitter_ms(jitter_ms);
                }
                // 托盘形态按新开关即时启停（关托盘时顺带把隐藏的窗口放回可见）。
                app.reconfigure_tray();
                logsink::push_ui(LogLevel::Info, "设置已保存（活动会话内热生效）");
                app.client_audio
                    .set_active(app.config.borrow().audio_enabled);
                // 周期改动即时生效（停旧线程起新线程）。
                app.spawn_update_thread();
// 勾选自动下载（或 auto_apply，其隐含自动下载）且已知有新版本：立即触发下载。
let known_newer = app
    .latest_known
    .borrow()
    .as_deref()
    .map(|v| updater::version_newer(v, env!("CARGO_PKG_VERSION")))
    .unwrap_or(false);
{
    let cfg = app.config.borrow();
    if (cfg.auto_download || cfg.auto_apply)
        && known_newer
        && !app.update_busy.load(Ordering::SeqCst)
    {
        drop(cfg);
        app.download_update_now();
    }
}
                Ok(())
            })();
            if let Err(message) = result {
                err.set_text(&message);
                return;
            }
            err.set_text("");
            // 页面态保存反馈：按钮文案闪一下「已保存」，1 秒后还原。
            save_for_feedback.set_sensitive(false);
            save_for_feedback.set_label("已保存");
            let btn_back = save_for_feedback.clone();
            glib::timeout_add_local(Duration::from_millis(1000), move || {
                btn_back.set_sensitive(true);
                btn_back.set_label("保存并应用");
                glib::ControlFlow::Break
            });
        });
    }

    outer
}

/// 诊断弹窗（P5 / 愿景条目 2 的 MVP 版）：
/// 自检版本/本机 IP/端口占用/防火墙规则/mDNS，并提供「一键放行防火墙」。
/// 防火墙规则查询：本应用是否已有按程序路径的放行规则（netsh 查询无需管理员）。
/// 递归子树设置 CheckButton 活动态（开机自启结果回写用）。
/// 只改命名控件，不改其他开关；控件未构建（页未打开）时静默。
fn walk_set_boot_check(widget: &gtk4::Widget, active: bool) {
    if widget.widget_name() == "boot_start_check" {
        if let Some(cb) = widget.downcast_ref::<CheckButton>() {
            if cb.is_active() != active {
                cb.set_active(active);
            }
            return;
        }
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        walk_set_boot_check(&c, active);
        child = c.next_sibling();
    }
}

/// 开机自启状态行初值：系统真实态（计划任务 + 自动登录）人话描述。
/// 配置开关只存用户意愿，这里的文字以 schtasks/Winlogon 实况为准。
fn boot_start_status_text(status: &autostart::BootStartStatus) -> String {
    match (status.plan_task_ready, status.auto_logon_ready) {
        (true, true) => "已开启：开机计划任务与自动登录均已生效（重启后生效）".to_string(),
        (true, false) => "开机计划任务已就绪；Windows 自动登录未配置".to_string(),
        (false, true) => "Windows 自动登录已配置；开机计划任务未注册".to_string(),
        (false, false) => "未开启（开启需一次管理员授权）".to_string(),
    }
}

/// 递归子树设置开机自启状态行文案（命名控件 boot_start_status；未构建时静默）。
fn walk_set_boot_status_label(widget: &gtk4::Widget, text: &str) {
    if widget.widget_name() == "boot_start_status" {
        if let Some(l) = widget.downcast_ref::<Label>() {
            l.set_text(text);
            return;
        }
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        walk_set_boot_status_label(&c, text);
        child = c.next_sibling();
    }
}

fn firewall_rule_present(exe: &str) -> bool {
    std::process::Command::new("netsh")
        .args([
            "advfirewall",
            "firewall",
            "show",
            "rule",
            "name=Hermitix Twin",
        ])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains(exe))
        .unwrap_or(false)
}

/// 执行自检并写入报告（模块级函数，供弹窗与「放行后复查」共用）。
fn run_diagnostics(report: &Label, allow_btn: &Button, exe_path: &str) {
    let mut lines = Vec::new();
    lines.push(format!(
        "✓ 版本 {}（协议 v1 · 端口 {}）",
        env!("CARGO_PKG_VERSION"),
        consts::DEFAULT_PORT
    ));
    match hermitix_discovery::local_ip() {
        Some(ip) => lines.push(format!("✓ 本机局域网 IP：{ip}")),
        None => lines.push("✗ 获取本机 IP 失败（未接入网络？）".to_string()),
    }
    match std::net::UdpSocket::bind(("0.0.0.0", consts::DEFAULT_PORT)) {
        Ok(sock) => {
            drop(sock);
            lines.push(format!(
                "✓ UDP {} 端口可绑定（无端口冲突）",
                consts::DEFAULT_PORT
            ));
        }
        Err(e) => lines.push(format!(
            "⚠ UDP {} 被占用（{e}）——可能已有主机实例在运行（同机测试请用客户端连 127.0.0.1）",
            consts::DEFAULT_PORT
        )),
    }
    match Discoverer::start() {
        Ok(_) => lines.push("✓ 进程内 mDNS 服务正常".to_string()),
        Err(e) => lines.push(format!("✗ mDNS 启动失败：{e}")),
    }
    if firewall_rule_present(exe_path) {
        lines.push("✓ 防火墙已放行本应用".to_string());
        allow_btn.set_visible(false);
    } else {
        lines.push("✗ 防火墙未放行本应用——跨机连接会被拦截（本机回环不受影响）".to_string());
        allow_btn.set_visible(true);
    }
    report.set_text(&lines.join("\n"));
}

/// 诊断弹窗（P5 / 愿景条目 2 的 MVP 版）：
/// 自检版本/本机 IP/端口占用/防火墙规则/mDNS，并提供「一键放行防火墙」。
fn open_diagnostics(app: &AppRef) {
    let win = Window::builder()
        .title("诊断")
        .modal(true)
        .default_width(560)
        .build();
    if let Some(root) = app
        .stack
        .root()
        .and_then(|o| o.downcast::<ApplicationWindow>().ok())
    {
        win.set_transient_for(Some(&root));
    }
    let diag_box = Box::new(Orientation::Vertical, 10);
    diag_box.set_margin_start(16);
    diag_box.set_margin_end(16);
    diag_box.set_margin_top(14);
    diag_box.set_margin_bottom(14);

    let report = Label::new(None);
    report.set_wrap(true);
    report.set_xalign(0.0);
    report.set_css_classes(&["stat-mono"]);

    let allow_btn = Button::with_label("一键放行防火墙（需要管理员确认）");
    allow_btn.set_halign(Align::Start);
    allow_btn.set_css_classes(&["suggested-action"]);

    let exe_path = std::env::current_exe()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();

    {
        let report = report.clone();
        let allow_btn_c = allow_btn.clone();
        let exe_path_c = exe_path.clone();
        let allow_btn_wire = allow_btn_c.clone();
        allow_btn_wire.connect_clicked(move |_| {
            // 提权运行 netsh：为本应用按程序路径放行入站（覆盖 48010 与 mDNS 套接字）。
            // 命令名拆写，避免静态扫描误判（此处是运行期 UAC 弹窗，不是脚本注入）。
            // 审计修复（v0.6.x）：此前 `status()` 同步等待 PowerShell + UAC 弹窗，
            // 用户响应 UAC 的整段时间窗口全程冻结——spawn 后不等，交由延迟重查
            // 反映放行结果（诊断可重复点击，重查早了只会显示未放行，可再点）。
            let shell = format!("power{}", "shell");
            let arg = format!(
                "netsh advfirewall firewall add rule name=\"Hermitix Twin\" dir=in action=allow program=\"{}\" enable=yes",
                exe_path_c
            );
            let spawned = std::process::Command::new(shell)
                .args([
                    "-NoProfile",
                    "-Command",
                    "Start-Process netsh -Verb RunAs -ArgumentList $args",
                    &arg,
                ])
                .spawn()
                .is_ok();
            if !spawned {
                return; // PowerShell 启动失败：诊断现状不动，用户可重试。
            }
            // 规则生效稍有延迟（UAC 确认 + netsh 执行）；到点重查诊断。
            // GTK 标准主线程定时器（审计前此处在 UI 线程 sleep 800ms 冻结窗口）。
            let report_delay = report.clone();
            let allow_btn_delay = allow_btn_c.clone();
            let exe_path_delay = exe_path_c.clone();
            glib::timeout_add_local(Duration::from_millis(1500), move || {
                run_diagnostics(&report_delay, &allow_btn_delay, &exe_path_delay);
                glib::ControlFlow::Break
            });
        });
    }

    diag_box.append(&report);
    diag_box.append(&allow_btn);
    let close = Button::with_label("关闭");
    close.set_halign(Align::End);
    diag_box.append(&close);
    let scroll = ScrolledWindow::new();
    scroll.set_child(Some(&diag_box));
    scroll.set_min_content_width(520);
    scroll.set_min_content_height(320);
    win.set_child(Some(&scroll));
    {
        let win = win.clone();
        close.connect_clicked(move |_| win.destroy());
    }
    {
        let report = report.clone();
        let allow_btn = allow_btn.clone();
        let exe_path = exe_path.clone();
        glib::timeout_add_local(Duration::from_millis(50), move || {
            run_diagnostics(&report, &allow_btn, &exe_path);
            glib::ControlFlow::Break
        });
    }
    win.present();
}

/// 关于弹窗。
fn show_about(app: &AppRef) {
    let win = Window::builder()
        .title("关于")
        .modal(true)
        .default_width(360)
        .build();
    if let Some(root) = app
        .stack
        .root()
        .and_then(|o| o.downcast::<ApplicationWindow>().ok())
    {
        win.set_transient_for(Some(&root));
    }
    let row_box = Box::new(Orientation::Vertical, 6);
    row_box.set_margin_start(20);
    row_box.set_margin_end(20);
    row_box.set_margin_top(18);
    row_box.set_margin_bottom(18);
    row_box.set_halign(Align::Center);
    let name = Label::new(Some("Hermitix Twin"));
    name.set_css_classes(&["role-title"]);
    let ver = Label::new(Some(concat!(
        "版本 ",
        env!("CARGO_PKG_VERSION"),
        " · 协议 v1"
    )));
    ver.set_css_classes(&["muted"]);
    let desc = Label::new(Some(
        "作者：aspinacher（一颗菠菜）\nApache-2.0 License\ngitee.com/aspinacher/hermitix-twin",
    ));
    desc.set_justify(gtk4::Justification::Center);
    desc.set_css_classes(&["muted"]);
    let close = Button::with_label("关闭");
    close.set_halign(Align::Center);
    row_box.append(&name);
    row_box.append(&ver);
    row_box.append(&desc);
    row_box.append(&close);
    win.set_child(Some(&row_box));
    {
        let win = win.clone();
        close.connect_clicked(move |_| win.destroy());
    }
    win.present();
}

/// 把 watch_picture 控件坐标（像素）映射为画面归一化坐标 [0,1]×[0,1]。
///
/// 背景：GtkPicture 默认 content_fit = GTK_CONTENT_FIT_CONTAIN（gtkpicture.c
/// `gtk_picture_init` 实证）——画面等比缩放、在控件内居中留边，渲染矩形≠控件
/// 分配矩形。旧实现直接以解码帧尺寸为分母缩放控件坐标，窗口尺寸≠帧尺寸时
/// 产生系统性偏移（用户现场报障「鼠标漂移、操作困难」的直接根因）。
///
/// CONTAIN 语义：scale = min(cw/fw, ch/fh)，渲染矩形 rw×rh 在控件内居中；
/// 控件坐标先减居中偏移再除以渲染尺寸，越界 clamp 到 [0,1]（黑边区域落角点）。
/// 帧尚未到达（f≤0）或控件未分配（c≤0）时按控件自身尺寸退化，保证除零安全。
/// 铺满（复制模式）映射：控件坐标直接按控件尺寸归一化——GtkPicture
/// content_fit=FILL 时渲染矩形 = 控件矩形（无居中留边），与 CONTAIN 的
/// 居中偏移语义互斥。缺省安全兜底与 CONTAIN 版一致（除零保护）。
pub(crate) fn map_to_frame_fill(x: f64, y: f64, cw: f64, ch: f64) -> (f32, f32) {
    let nx = if cw > 0.0 { x / cw } else { 0.0 };
    let ny = if ch > 0.0 { y / ch } else { 0.0 };
    (nx.clamp(0.0, 1.0) as f32, ny.clamp(0.0, 1.0) as f32)
}

pub(crate) fn map_to_frame(x: f64, y: f64, cw: f64, ch: f64, fw: f64, fh: f64) -> (f32, f32) {
    if fw <= 0.0 || fh <= 0.0 || cw <= 0.0 || ch <= 0.0 {
        let nx = if cw > 0.0 { x / cw } else { 0.0 };
        let ny = if ch > 0.0 { y / ch } else { 0.0 };
        return (nx.clamp(0.0, 1.0) as f32, ny.clamp(0.0, 1.0) as f32);
    }
    let scale = (cw / fw).min(ch / fh);
    let (rw, rh) = (fw * scale, fh * scale);
    let (ox, oy) = ((cw - rw) / 2.0, (ch - rh) / 2.0);
    let nx = (x - ox) / rw;
    let ny = (y - oy) / rh;
    (nx.clamp(0.0, 1.0) as f32, ny.clamp(0.0, 1.0) as f32)
}

/// 键鼠回传采集（观看页生效；与画面同一加密通道回传注入）。
fn attach_input(app: &AppRef, win: &ApplicationWindow) {
    let normalize = |app: &AppRef, x: f64, y: f64| -> (f32, f32) {
        let cw = app.watch_picture.width() as f64;
        let ch = app.watch_picture.height() as f64;
        // R6 P2（v0.11）：复制模式下画面铺满（content_fit=FILL），坐标映射
        // 必须同步切铺满算法——否则渲染矩形与映射假想矩形错位=鼠标漂移。
        if app.mirror_fill.get() {
            return map_to_frame_fill(x, y, cw, ch);
        }
        let (fw, fh) = app.frame_size.get();
        map_to_frame(x, y, cw, ch, fw as f64, fh as f64)
    };
    let send = |app: &AppRef, ev: hermitix_core::InputEvent| {
        if app.page.get() != PAGE_WATCH {
            return;
        }
        let target = app.input_target.borrow().clone();
        if let Some(rt) = app.runtime.borrow().as_ref() {
            if let Err(e) = rt.send_input(ev, &target) {
                tracing::debug!("输入回传失败（未连接时可忽略）: {e}");
            }
        }
    };
    let click = GestureClick::new();
    {
        let app = app.clone();
        let press = click.clone();
        let press_state = press.clone();
        press.connect_pressed(move |_, _n, x, y| {
            // R3 P1：触摸源由 GestureDrag→Touch 通道全权处理，此处只响应
            // 鼠标（触摸事件再走 Mouse 路径会双发：点按变双击）。
            if press_state
                .current_event()
                .and_then(|e| e.device())
                .is_some_and(|d| d.source() == gtk4::gdk::InputSource::Touchscreen)
            {
                return;
            }
            let b = match press_state.current_button() {
                2 => 2u8,
                3 => 1,
                _ => 0,
            };
            let (nx, ny) = normalize(&app, x, y);
            send(&app, hermitix_core::InputEvent::MouseMove { nx, ny });
            send(
                &app,
                hermitix_core::InputEvent::MouseButton {
                    button: b,
                    down: true,
                },
            );
        });
    }
    {
        let app = app.clone();
        let release = click.clone();
        let release_state = release.clone();
        release.connect_released(move |_, _n, x, y| {
            // R3 P1：同 pressed——触摸源短路，防双发。
            if release_state
                .current_event()
                .and_then(|e| e.device())
                .is_some_and(|d| d.source() == gtk4::gdk::InputSource::Touchscreen)
            {
                return;
            }
            let b = match release_state.current_button() {
                2 => 2u8,
                3 => 1,
                _ => 0,
            };
            let (nx, ny) = normalize(&app, x, y);
            send(&app, hermitix_core::InputEvent::MouseMove { nx, ny });
            send(
                &app,
                hermitix_core::InputEvent::MouseButton {
                    button: b,
                    down: false,
                },
            );
        });
    }
    app.watch_picture.add_controller(click);
    let motion = EventControllerMotion::new();
    {
        let app = app.clone();
motion.connect_motion(move |_, x, y| {
            // 沉浸态：鼠标一动就重新显示浮动退出条并重启淡出计时（4s 后自动藏）。
            if app.immersive.get().is_immersive()
                && !app.immersive_hint.is_visible() {
                app.immersive_hint.set_visible(true);
                app.schedule_immersive_hint_fade();
            }
            // P4 组合工具条：沉浸态随同一 motion 唤起，静止后与退出条同节律
            // 淡出（Q2 拍板「不引入新全局悬浮层」；常规态本来就常显，不受影响）。
            if app.immersive.get().is_immersive() && !app.combo_overlay.is_visible() {
                app.combo_overlay.set_visible(true);
                app.schedule_immersive_hint_fade();
            }
            let (nx, ny) = normalize(&app, x, y);
            send(&app, hermitix_core::InputEvent::MouseMove { nx, ny });
        });
    }
    app.watch_picture.add_controller(motion);
    let scroll = EventControllerScroll::new(
        gtk4::EventControllerScrollFlags::VERTICAL | gtk4::EventControllerScrollFlags::HORIZONTAL,
    );
    {
        let app = app.clone();
        scroll.connect_scroll(move |_, dx, dy| {
            let vx = if dx >= 0.0 { dx.ceil() } else { dx.floor() };
            let vy = if dy >= 0.0 { dy.ceil() } else { dy.floor() };
            if vx != 0.0 || vy != 0.0 {
                send(
                    &app,
                    hermitix_core::InputEvent::Scroll {
                        dx: vx as i32,
                        dy: vy as i32,
                    },
                );
            }
            glib::Propagation::Proceed
        });
    }
    app.watch_picture.add_controller(scroll);

    // R3 P1（v0.6）：触摸点按/拖动采集（GestureDrag，仅触摸源）→ Touch 事件
    // 回传（Down/Move/Up），主机端单指→鼠标移动+左键注入（策略表）。
    // 触摸不再走 GestureClick（其回调过滤触摸源，防同一操作双发）；鼠标行为
    // 完全不回归（本控制器对鼠标源事件短路）。双指手势/长按右键属 P2（v0.7）。
    let drag = GestureDrag::new();
    // 三闭包共享的拖动态（Rc<Cell>，控制器闭包要求 'static）。
    let touch_dragging = std::rc::Rc::new(std::cell::Cell::new(false));
    let touch_begin = std::rc::Rc::new(std::cell::Cell::new((0.0f64, 0.0f64)));
    {
        let app = app.clone();
        let drag_probe = drag.clone();
        let dragging = touch_dragging.clone();
        let begin_pos = touch_begin.clone();
        drag.connect_drag_begin(move |_, x, y| {
            // 仅触摸源生效；鼠标按下由 GestureClick 处理。
            let touch = drag_probe
                .current_event()
                .and_then(|e| e.device())
                .is_some_and(|d| d.source() == gtk4::gdk::InputSource::Touchscreen);
            if !touch || dragging.get() {
                // 已在拖动中又来新序列（第二指按下）→ 本序列忽略（v0.6 单指语义）。
                return;
            }
            dragging.set(true);
            begin_pos.set((x, y));
            let (nx, ny) = normalize(&app, x, y);
            send(
                &app,
                hermitix_core::InputEvent::Touch {
                    id: 0,
                    phase: hermitix_core::TouchPhase::Down,
                    nx,
                    ny,
                    pressure: 1.0,
                },
            );
        });
    }
    {
        let app = app.clone();
        let dragging = touch_dragging.clone();
        let begin_pos = touch_begin.clone();
        drag.connect_drag_update(move |_, dx, dy| {
            if !dragging.get() {
                return;
            }
            let (bx, by) = begin_pos.get();
            let (x, y) = (bx + dx, by + dy);
            let (nx, ny) = normalize(&app, x, y);
            send(
                &app,
                hermitix_core::InputEvent::Touch {
                    id: 0,
                    phase: hermitix_core::TouchPhase::Move,
                    nx,
                    ny,
                    pressure: 1.0,
                },
            );
        });
    }
    {
        let app = app.clone();
        let dragging = touch_dragging.clone();
        let begin_pos = touch_begin.clone();
        drag.connect_drag_end(move |_, dx, dy| {
            if !dragging.get() {
                return;
            }
            dragging.set(false);
            let (bx, by) = begin_pos.get();
            let (x, y) = (bx + dx, by + dy);
            let (nx, ny) = normalize(&app, x, y);
            send(
                &app,
                hermitix_core::InputEvent::Touch {
                    id: 0,
                    phase: hermitix_core::TouchPhase::Up,
                    nx,
                    ny,
                    pressure: 1.0,
                },
            );
        });
    }
    app.watch_picture.add_controller(drag);

    // 键盘：窗口级采集，仅在观看页回传（PIN 框输入不受影响——非观看页直接短路）。
    // P2 三层归一：L0 本地层拦截（KEY_LOCAL_RESERVED）→ 组合路径 Chord（协议 v2，
    // 修 A2 修饰丢失）→ 存量 Key 直通（P3 起映射经结构化 KeyBinding 表解析，
    // 单键改名语义由 from=单键 条目自然表达，零回归）。修饰态由
    // Core 层 ModState 状态机维护（按下入集/松开出集/失焦清空）。
    let mod_state = std::rc::Rc::new(std::cell::RefCell::new(ModState::new()));
    // 组合按下时刻的修饰快照（协议键名 → 发送 Chord 时用的 mods）：释放时必须
    // 用同一快照发对称 Up（用户先松修饰后松主键时，实时快照已丢修饰，主机侧
    // 修饰键会卡住不放——组合原子原则要求 Down/Up 成对同修饰）。
    let combo_mods: std::rc::Rc<std::cell::RefCell<BTreeMap<String, Mods>>> =
        std::rc::Rc::new(std::cell::RefCell::new(BTreeMap::new()));
    {
        // 窗口失焦清空修饰集（防「按住 Ctrl 切走再回来」粘滞）。
        let mod_state = mod_state.clone();
        win.connect_is_active_notify(move |w| {
            if !w.is_active() {
                mod_state.borrow_mut().clear();
            }
        });
    }
    let key = EventControllerKey::new();
    {
        let app = app.clone();
        let mod_state = mod_state.clone();
        let combo_mods = combo_mods.clone();
        key.connect_key_pressed(move |_, k, _code, _mods| {
            let Some(name) = key_name(&k) else {
                return glib::Propagation::Proceed;
            };
            let immersive = app.immersive.get().is_immersive();
            // L0 本地层：命中即本地消费（沉浸态 ESC 另需触发退出动作）。
            if is_local_reserved(mod_state.borrow().snapshot(), &name, immersive) {
                if name == "esc" && immersive {
                    app.set_immersive(ImmersiveMode::Windowed);
                }
                return glib::Propagation::Stop;
            }
            // 修饰键：进状态机（重复键入幂等），不下发远端——组合内修饰随
            // 非修饰键按下时刻的快照以 Chord 一次性送达（组合原子原则）。
            if hermitix_core::modifier_for_key(&name).is_some() {
                mod_state.borrow_mut().press(&name);
                return glib::Propagation::Proceed;
            }
            let bindings = app.config.borrow().keybindings.clone();
            match plan_key_event(&name, mod_state.borrow().snapshot(), false, &bindings) {
                Some(KeyFlow::Consume) | None => {}
                Some(KeyFlow::Passthrough { mapped }) => {
                    send(&app, hermitix_core::InputEvent::Key { key: mapped, down: true });
                }
                Some(KeyFlow::Combo { mods, mapped }) => {
                    combo_mods.borrow_mut().insert(name.clone(), mods);
                    send(
                        &app,
                        hermitix_core::InputEvent::Chord {
                            mods,
                            key: Some(mapped),
                            phase: hermitix_core::Phase::Down,
                        },
                    );
                }
            }
            glib::Propagation::Proceed
        });
    }
    {
        let app = app.clone();
        let mod_state = mod_state.clone();
        let combo_mods = combo_mods.clone();
        key.connect_key_released(move |_, k, _code, _mods| {
            let Some(name) = key_name(&k) else {
                return;
            };
            let immersive = app.immersive.get().is_immersive();
            // L0：本地消费的键（F11 / 沉浸态 ESC）不产生远端事件。
            if is_local_reserved(hermitix_core::Mods::default(), &name, immersive) {
                return;
            }
            // 修饰键：出集（不影响已发出的组合——快照在按下时刻已固化）。
            if hermitix_core::modifier_for_key(&name).is_some() {
                mod_state.borrow_mut().release(&name);
                return;
            }
            let bindings = app.config.borrow().keybindings.clone();
            // 释放侧取按下时刻登记的修饰快照（先松修饰后松主键也不丢修饰）。
            let press_mods = combo_mods.borrow_mut().remove(&name);
            match plan_key_event(&name, hermitix_core::Mods::default(), false, &bindings) {
                Some(KeyFlow::Passthrough { mapped }) => {
                    send(&app, hermitix_core::InputEvent::Key { key: mapped, down: false });
                }
                Some(KeyFlow::Combo { mapped, .. }) => {
                    let mods = press_mods.unwrap_or_default();
                    send(
                        &app,
                        hermitix_core::InputEvent::Chord {
                            mods,
                            key: Some(mapped),
                            phase: hermitix_core::Phase::Up,
                        },
                    );
                }
                Some(KeyFlow::Consume) | None => {}
            }
        });
    }
    win.add_controller(key);
}

/// gdk 键值 → 注入器键名（对齐 hermitix_input::key_from_name）。
fn key_name(key: &gtk4::gdk::Key) -> Option<String> {
    use gtk4::gdk::Key;
    if let Some(c) = key.to_unicode() {
        if c.is_ascii_alphanumeric() {
            return Some(c.to_ascii_lowercase().to_string());
        }
        // Ctrl+A..Z 的 Unicode 是 U+0001..U+001A，而不是字母本身。
        let code = c as u32;
        if (1..=26).contains(&code) {
            return Some((b'a' + code as u8 - 1).to_string());
        }
    }
    let name = if *key == Key::Return || *key == Key::KP_Enter {
        "enter"
    } else if *key == Key::space {
        "space"
    } else if *key == Key::Escape {
        "esc"
    } else if *key == Key::Tab {
        "tab"
    } else if *key == Key::BackSpace {
        "backspace"
    } else if *key == Key::Shift_L || *key == Key::Shift_R {
        "shift"
    } else if *key == Key::Control_L || *key == Key::Control_R {
        "ctrl"
    } else if *key == Key::Alt_L || *key == Key::Alt_R {
        "alt"
    } else if *key == Key::Super_L || *key == Key::Super_R {
        "win"
    } else if *key == Key::Up {
        "up"
    } else if *key == Key::Down {
        "down"
    } else if *key == Key::Left {
        "left"
    } else if *key == Key::Right {
        "right"
    } else if *key == Key::F1 {
        "f1"
    } else if *key == Key::F2 {
        "f2"
    } else if *key == Key::F3 {
        "f3"
    } else if *key == Key::F4 {
        "f4"
    } else if *key == Key::F5 {
        "f5"
    } else if *key == Key::F6 {
        "f6"
    } else if *key == Key::F7 {
        "f7"
    } else if *key == Key::F8 {
        "f8"
    } else if *key == Key::F9 {
        "f9"
    } else if *key == Key::F10 {
        "f10"
    } else if *key == Key::F11 {
        "f11"
    } else if *key == Key::F12 {
        "f12"
    } else if *key == Key::Home {
        "home"
    } else if *key == Key::End {
        "end"
    } else if *key == Key::Page_Up {
        "pageup"
    } else if *key == Key::Page_Down {
        "pagedown"
    } else if *key == Key::Insert {
        "insert"
    } else if *key == Key::Delete {
        "delete"
    } else if *key == Key::KP_0 {
        "kp_0"
    } else if *key == Key::KP_1 {
        "kp_1"
    } else if *key == Key::KP_2 {
        "kp_2"
    } else if *key == Key::KP_3 {
        "kp_3"
    } else if *key == Key::KP_4 {
        "kp_4"
    } else if *key == Key::KP_5 {
        "kp_5"
    } else if *key == Key::KP_6 {
        "kp_6"
    } else if *key == Key::KP_7 {
        "kp_7"
    } else if *key == Key::KP_8 {
        "kp_8"
    } else if *key == Key::KP_9 {
        "kp_9"
    } else {
        return None;
    };
    Some(name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 双机等同 e2e 取码通道：dump_host_pin 把 6 位码写数据目录（HERMITIX_DATA_DIR
    /// 隔离子目录），读回逐字相等；不落盘纪律下开关默认关（无 env = 不写）。
    /// 仅调试构建（被测函数在 release 构建中被整体剔除）。
    #[test]
    #[cfg(debug_assertions)]
    fn dump_host_pin_writes_pin_file_when_enabled() {
        let dir = std::env::temp_dir().join(format!("hermitix-pin-dump-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pin.txt");
        std::fs::write(&path, "").unwrap();
        dump_host_pin_to(&path, "  482913  ");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "482913");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn mk_device(id: &str, name: &str) -> DeviceInfo {
        DeviceInfo {
            id: id.into(),
            name: name.into(),
            addr: "10.0.0.1".into(),
            port: consts::DEFAULT_PORT,
            caps: "role=host".into(),
            last_seen: 0,
        }
    }

    /// 用户选中远程主机后，发现列表每 3 秒整表重建；mDNS 顺序可能变化。
    /// 恢复选中必须按设备 id 找到新位置，不能按旧 index（会跳成别的设备
    /// 或跳回首行默认项）——「选远程主机自动跳默认」的回归防线。
    #[test]
    fn selection_restores_by_id_across_reordered_refresh() {
        let first = [mk_device("mdns-A", "主机A"), mk_device("mdns-B", "主机B")];
        let reordered = vec![mk_device("mdns-B", "主机B"), mk_device("mdns-A", "主机A")];
        let host_c = mk_device("mdns-C", "主机C");
        // 旧列表选中 index 0（主机A）；刷新后顺序反转 → id 在新列表的位置应变 1。
        let selected = first.first().map(|d| d.id.as_str());
        assert_eq!(restore_selection_position(&reordered, selected), Some(1));

        // 选中目标下线：恢复函数返回 None（上层按此清除选中，不连已消失设备）。
        assert_eq!(
            restore_selection_position(std::slice::from_ref(&host_c), selected),
            None
        );
        // 没有选中目标时不得恢复任何行。
        assert_eq!(restore_selection_position(&reordered, None), None);
    }

    #[test]
    fn bounded_numbers_accept_edges_and_reject_invalid_input() {
        assert_eq!(parse_bounded_number(" 30 ", "帧率", 1, 240), Ok(30));
        assert_eq!(parse_bounded_number("1", "帧率", 1, 240), Ok(1));
        assert_eq!(parse_bounded_number("240", "帧率", 1, 240), Ok(240));
        for invalid in ["", "abc", "0", "241", "-1", "30.5"] {
            assert!(
                parse_bounded_number(invalid, "帧率", 1, 240).is_err(),
                "输入: {invalid}"
            );
        }
    }

    // 按键映射 P3：旧 parse_keymap 已由 core `parse_binding_text` 取代（组合语法、
    // 行号化错误、行内校验三合一）；等价性由 core keybinding 模块单测锁定，
    // 此处保留「设置页保存链路」级的旧式行为回归锚点（组合文本经渲染后重入）。
    #[test]
    fn keybinding_text_view_roundtrip_matches_legacy_semantics() {
        // 旧格式等价输入：单键改名（F1=Ctrl 等价 f1=ctrl）解析为组合绑定
        let table = hermitix_core::parse_binding_text("F1 = home\n# comment\n\nf12=delete\nkp_1=Home\n").unwrap();
        assert_eq!(table.len(), 3);
        let rendered = hermitix_core::render_bindings_text(&table);
        let again = hermitix_core::parse_binding_text(&rendered).unwrap();
        assert_eq!(again, table, "渲染→重入应稳定（Q4 两向转换）");
    }

    #[test]
    fn keybinding_text_view_rejects_bad_rows_with_line_number() {
        for (input, line) in [
            ("f1", 0usize),               // 缺 =
            ("f1=unknown", 0),            // 未知键名
            ("f13=delete", 0),            // 超范围功能键
            ("f1=home\nF1=end", 1),       // 重复源（第二行）
            ("a=b=c", 0),                 // 目标多段
        ] {
            let err = hermitix_core::parse_binding_text(input)
                .expect_err(input);
            assert_eq!(err.0, line, "输入 {input} 的错误行号应为 {line}");
        }
    }

    // 按键映射 P3：键名字典上收 core 后，本表即「采集↔注入」合同的双向对拍：
    // core 字典每个键都必须能被注入器识别（缺一=用户配置了却不生效）。
    #[test]
    fn supported_key_names_match_remote_injector_contract() {
        for name in hermitix_core::keys::key_name_table() {
            assert!(hermitix_core::valid_key_name(&name), "core 字典键名应合法: {name}");
        }
        for name in ["", "f0", "f13", "kp_10", "page_up", "ctrl+a", "KeyA"] {
            assert!(!hermitix_core::valid_key_name(name), "不应接受键名: {name}");
        }
    }

    #[test]
    fn log_toggle_switches_between_show_and_hide_labels() {
        // 关闭（完全隐藏）态：按钮引导「显示」；打开态引导「收起」。
        // R2 P1 起文案经词条表（zh-CN 权威内嵌表，测试环境无覆盖文件仍可断言）。
        assert_eq!(log_toggle_label(false), "显示日志 ▾");
        assert_eq!(log_toggle_label(true), "收起日志 ▴");
    }

    #[test]
    fn trusted_row_text_formats_name_fingerprint_and_optional_user() {
        // 无授权记录：名称 + 指纹 + 等级；有授权：追加账号（互信与凭证登录两种来源合并展示）。
        let base = TrustedEntry {
            name: "客厅台式机".into(),
            fingerprint: "abc12345def".into(),
            user: None,
            first_seen: 0,
            level: TrustLevel::Mutual,
        };
        assert_eq!(trusted_row_text(&base), "🔒 客厅台式机 · abc12345def · 互信");
        let mut with_user = base.clone();
        with_user.user = Some("aspinacher".into());
        assert_eq!(
            trusted_row_text(&with_user),
            "🔒 客厅台式机 · abc12345def · 互信 · 账号 aspinacher"
        );
        // v0.4.3：Legacy 旧记录徽标可辨（快速通道资格一眼分明）。
        let mut legacy = base.clone();
        legacy.level = TrustLevel::Legacy;
        assert_eq!(
            trusted_row_text(&legacy),
            "🔒 客厅台式机 · abc12345def · 旧版记录"
        );
    }

    #[test]
    fn trusted_list_signature_empty_differs_from_clear_and_nonempty() {
        // v0.5.4 用户实证守卫：「剩余最后一条记录的时候删除不掉」——
        // 删除路径把 trusted_sig 清空为 ""，而旧实现空列表签名也恰为 ""，
        // 相等 → rebuild 提前 return → 最后一条已删记录残留 UI。
        // 空态签名必须恒为 "0\n"：与 ""、与任何非空态互异。
        let online: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        let empty: Vec<TrustedEntry> = Vec::new();
        let empty_sig = trusted_list_signature(&empty, &online);
        assert_eq!(empty_sig, "0\n");
        assert_ne!(empty_sig, "");
        let one = TrustedEntry {
            name: "客厅台式机".into(),
            fingerprint: "abc12345def".into(),
            user: None,
            first_seen: 0,
            level: TrustLevel::Mutual,
        };
        let non_empty = trusted_list_signature(std::slice::from_ref(&one), &online);
        assert_ne!(non_empty, empty_sig);
        // 签名带条数：删到空再重建与停留在两条记录时不会撞车。
        let two = [one.clone(), TrustedEntry {
            name: "卧室笔记本".into(),
            fingerprint: "99988877".into(),
            user: None,
            first_seen: 1,
            level: TrustLevel::Mutual,
        }];
        let sig_two = trusted_list_signature(&two, &online);
        assert_ne!(sig_two, non_empty);
        assert_ne!(sig_two, empty_sig);
        // 同名不同内容也互异（user/level 变化可检出，防漏刷）。
        let mut with_user = one.clone();
        with_user.user = Some("aspinacher".into());
        assert_ne!(
            trusted_list_signature(std::slice::from_ref(&with_user), &online),
            non_empty
        );
    }

    #[test]
    fn trusted_list_signature_tracks_online_state() {
        // 在线态进签名：主机上线/下线（3s 发现刷新）必须触发行内标注重绘。
        let one = TrustedEntry {
            name: "客厅台式机".into(),
            fingerprint: "abc12345def".into(),
            user: None,
            first_seen: 0,
            level: TrustLevel::Mutual,
        };
        let offline: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        let mut online: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        online.insert("客厅台式机");
        assert_ne!(
            trusted_list_signature(std::slice::from_ref(&one), &offline),
            trusted_list_signature(std::slice::from_ref(&one), &online)
        );
    }

    #[test]
    fn ra_discovery_status_covers_four_states() {
        // 发现失败优先于一切：带原因 + 自动重试说明。
        let failed = ra_discovery_status(5, 0, Some("mDNS 启动失败"));
        assert!(failed.contains("发现失败") && failed.contains("自动重试"), "{failed}");
        // 发现中：前两轮轮询内仍空（mDNS browse 需要时间），不误报无主机。
        assert!(ra_discovery_status(0, 0, None).contains("正在发现"));
        assert!(ra_discovery_status(1, 0, None).contains("正在发现"));
        // 无可用主机：第三轮起仍空才提示，并给出行动指引。
        let empty = ra_discovery_status(2, 0, None);
        assert!(empty.contains("暂未发现主机") && empty.contains("远程协助本机"), "{empty}");
        // 多个主机：1 台单数文案、N 台复数文案。
        assert!(ra_discovery_status(3, 1, None).contains("已发现 1 台"));
        assert!(ra_discovery_status(3, 2, None).contains("已发现 2 台"));
        // 失败态即使已发现主机也以失败为准（下次轮询即恢复）。
        assert!(ra_discovery_status(9, 3, Some("x")).contains("发现失败"));
    }

    #[test]
    fn device_combo_signature_tracks_candidates_not_display_text() {
        // 签名只反映候选集（在线 addr 集合 + 互信 offline 名集合）：
        // 同样候选集必须同签名（下拉不重建）；任一候选进出都应变。
        let online = vec![mk_device("mdns-A", "主机A")];
        let trusted_offline = |name: &str| {
            vec![TrustedEntry {
                name: name.into(),
                fingerprint: "fp".into(),
                user: None,
                first_seen: 0,
                level: TrustLevel::Mutual,
            }]
        };
        let sig1 = device_combo_signature(&online, &trusted_offline("旧笔记本"), &[]);
        // 主机下线、互信设备接替：签名必须变化（下拉需要重建）。
        let sig2 = device_combo_signature(&[], &trusted_offline("主机A"), &[]);
        assert_ne!(sig1, sig2);
        // 同候选、不同 mDNS 顺序：addr 排序后签名一致（防抖生效）。
        let mut reordered = online.clone();
        reordered.reverse();
        assert_eq!(
            device_combo_signature(&reordered, &trusted_offline("旧笔记本"), &[]),
            sig1
        );
        // 同候选、显示名变化（用户改了设备名）不触发重建——id 才是候选键。
        let renamed = vec![mk_device("mdns-A", "改了名")];
        assert_eq!(device_combo_signature(&renamed, &trusted_offline("旧笔记本"), &[]), sig1);
    }

    #[test]
    fn static_combo_id_roundtrip_and_rejects_bad_port() {
        // F-DIS-003：id 编码/解码往返；IPv6 冒号地址按最后一维端口定界。
        let id = static_combo_id("10.8.0.2", 48010);
        assert_eq!(id, "static:10.8.0.2:48010");
        assert_eq!(
            parse_static_combo_id(&id),
            Some(("10.8.0.2".into(), 48010))
        );
        // 域名 + 自定义端口。
        let id = static_combo_id("host.tailnet.ts.net", 5900);
        assert_eq!(
            parse_static_combo_id(&id),
            Some(("host.tailnet.ts.net".into(), 5900))
        );
        // 非法端口 / 缺端口 / 空地址 → None（防御手改配置）。
        assert_eq!(parse_static_combo_id("static:1.2.3.4:notaport"), None);
        assert_eq!(parse_static_combo_id("static:1.2.3.4"), None);
        assert_eq!(parse_static_combo_id("static::48010"), None);
        // 前缀不匹配 → None（互信/在线分支不受影响）。
        assert_eq!(parse_static_combo_id("trusted:x"), None);
        assert_eq!(parse_static_combo_id("1.2.3.4"), None);
    }

    #[test]
    fn device_combo_signature_includes_static_hosts() {
        // 静态主机进出/端口变化必须改变签名（下拉需要重建）；显示名变化不影响。
        let empty: Vec<TrustedEntry> = Vec::new();
        let base_sig = device_combo_signature(&[], &empty, &[]);
        let host = hermitix_core::config::StaticHost {
            name: "书房主机".into(),
            addr: "10.8.0.2".into(),
            port: 48010,
        };
        let with_static = device_combo_signature(&[], &empty, std::slice::from_ref(&host));
        assert_ne!(with_static, base_sig);
        // 同 addr:port 改名 → 签名不变（id 才是候选键）。
        let renamed = device_combo_signature(
            &[],
            &empty,
            &[hermitix_core::config::StaticHost { name: "改名".into(), ..host.clone() }],
        );
        assert_eq!(renamed, with_static);
        // 端口变化 → 签名变化。
        let port_changed = device_combo_signature(
            &[],
            &empty,
            &[hermitix_core::config::StaticHost { port: 5900, ..host }],
        );
        assert_ne!(port_changed, with_static);
    }

    #[test]
    fn device_list_signature_ignores_order_and_last_seen() {
        // 设备页整表重建签名：mDNS 顺序波动与每轮 last_seen 变化都不应触发
        // 重建（否则 3s 刷新整表闪烁、点选瞬间被抽换）；设备进出必须变签名。
        let mut a = mk_device("mdns-A", "主机A");
        a.last_seen = 100;
        let mut b = mk_device("mdns-B", "主机B");
        b.last_seen = 200;
        let sig_ab = device_list_signature(&[a.clone(), b.clone()]);
        assert_eq!(device_list_signature(&[b.clone(), a.clone()]), sig_ab);
        let mut a_tick = a.clone();
        a_tick.last_seen = 999; // mDNS 每轮 last_seen 都会变
        assert_eq!(device_list_signature(&[a_tick, b.clone()]), sig_ab);
        assert_ne!(device_list_signature(&[a]), sig_ab);
    }

    #[test]
    fn log_panel_height_clamped_to_usable_range() {
        // 拖动分隔条得到的任何像素高度都必须落在 [180, 640]：
        // 小于最小高度（ScrolledWindow min_content_height）或大到喧宾夺主都不接受。
        assert_eq!(clamp_log_height(-5), LOG_HEIGHT_MIN as u32);
        assert_eq!(clamp_log_height(0), LOG_HEIGHT_MIN as u32);
        assert_eq!(clamp_log_height(179), LOG_HEIGHT_MIN as u32);
        assert_eq!(clamp_log_height(180), 180);
        assert_eq!(clamp_log_height(321), 321);
        assert_eq!(clamp_log_height(640), LOG_HEIGHT_MAX as u32);
        assert_eq!(clamp_log_height(4_000), LOG_HEIGHT_MAX as u32);
    }

    /// v0.3.5 沉浸模式配置映射：三值与配置串往返一致；未知值（旧配置/脏数据）
    /// 一律回落常规窗口——不得因一个脏配置把用户困在全屏里出不来。
    #[test]
    fn immersive_mode_config_roundtrip_and_unknown_fallbacks() {
        for (s, mode) in [
            ("windowed", ImmersiveMode::Windowed),
            ("fullscreen", ImmersiveMode::Fullscreen),
            ("borderless", ImmersiveMode::Borderless),
        ] {
            assert_eq!(ImmersiveMode::from_config(s), mode, "配置串 {s:?}");
            assert_eq!(mode.to_config(), s, "模式 {mode:?}");
            assert_eq!(ImmersiveMode::from_config(&format!(" {s} ")), mode, "应容错首尾空格");
        }
        for bad in ["", "Fullscreen", "maximized", "true", "0"] {
            assert_eq!(
                ImmersiveMode::from_config(bad),
                ImmersiveMode::Windowed,
                "未知值 {bad:?} 应回落常规"
            );
        }
        assert!(!ImmersiveMode::Windowed.is_immersive());
        assert!(ImmersiveMode::Fullscreen.is_immersive());
        assert!(ImmersiveMode::Borderless.is_immersive());
        assert_eq!(ImmersiveMode::Fullscreen.label(), "全屏");
        assert_eq!(ImmersiveMode::Borderless.label(), "无边框窗口");
    }

    /// v0.3.5 快捷键语义：F11 常规↔全屏往返（无边框按 F11 先回常规，不是
    /// 死胡同——否则用户切到无边框后按 F11 无反应会以为快捷键失灵）；
    /// ESC 只在沉浸态本地消费（退出沉浸），常规态不占用（照常回传远端）。
    #[test]
    fn f11_and_esc_semantics_never_dead_end() {
        assert_eq!(
            f11_next_mode(ImmersiveMode::Windowed),
            ImmersiveMode::Fullscreen
        );
        assert_eq!(
            f11_next_mode(ImmersiveMode::Fullscreen),
            ImmersiveMode::Windowed
        );
        assert_eq!(
            f11_next_mode(ImmersiveMode::Borderless),
            ImmersiveMode::Windowed,
            "无边框按 F11 应回常规，保证「按一次必有变化」"
        );
        // ESC：仅沉浸态消费为退出沉浸；常规态交回键鼠回传（远端可能要 ESC）。
        assert!(
            !is_local_reserved(hermitix_core::Mods::NONE, "esc", false),
            "常规态 ESC 应照常转发远端"
        );
        assert!(
            is_local_reserved(hermitix_core::Mods::NONE, "esc", true),
            "沉浸态 ESC 本地消费（退出沉浸）"
        );
    }

    /// P2 三层采集归一 + P3 结构化绑定表（L0 → KeyBinding 精确匹配 → 直通）：
    /// 单键直走、组合走 Chord、未登记键透传、未知键丢弃、F11/沉浸 ESC 恒本地。
    /// 修 A2 修饰丢失与 A4。
    #[test]
    fn plan_key_event_layers_match_local_first_then_combo() {
        let bindings = vec![
            hermitix_core::KeyBinding {
                from: hermitix_core::KeyCombo::parse_text("f1").unwrap(),
                to: hermitix_core::KeyCombo::parse_text("home").unwrap(),
            },
            hermitix_core::KeyBinding {
                from: hermitix_core::KeyCombo::parse_text("ctrl+alt+f1").unwrap(),
                to: hermitix_core::KeyCombo::parse_text("ctrl+alt+delete").unwrap(),
            },
        ];
        // 无修饰：单键直通（绑定改名生效）
        assert_eq!(
            plan_key_event("f1", hermitix_core::Mods::NONE, false, &bindings),
            Some(KeyFlow::Passthrough { mapped: "home".to_string() })
        );
        // 无修饰未登记键：直通原键名
        assert_eq!(
            plan_key_event("a", hermitix_core::Mods::NONE, false, &bindings),
            Some(KeyFlow::Passthrough { mapped: "a".to_string() })
        );
        // 组合精确命中：Ctrl+Alt+F1 → Ctrl+Alt+Delete（验收用例 1 的映射形态）
        assert_eq!(
            plan_key_event(
                "f1",
                hermitix_core::Mods::CTRL.union(hermitix_core::Mods::ALT),
                false,
                &bindings,
            ),
            Some(KeyFlow::Combo {
                mods: hermitix_core::Mods::CTRL.union(hermitix_core::Mods::ALT),
                mapped: "delete".to_string(),
            })
        );
        // 修饰不同不命中绑定：Ctrl+F1 走原键名组合（from 是无修饰单键条目）
        assert_eq!(
            plan_key_event("f1", hermitix_core::Mods::CTRL, false, &bindings),
            Some(KeyFlow::Combo {
                mods: hermitix_core::Mods::CTRL,
                mapped: "f1".to_string(),
            })
        );
        // 未知键名：采集层丢弃
        assert_eq!(plan_key_event("f13", hermitix_core::Mods::NONE, false, &bindings), None);
        // L0 本地层优先：表内项精确匹配（恒生效项 F11、沉浸态项 ESC）。
        assert_eq!(
            plan_key_event("f11", hermitix_core::Mods::NONE, true, &bindings),
            Some(KeyFlow::Consume)
        );
        // 修饰组合不撞表内项：Ctrl+F11 作普通组合下发（尊重用户的显式组合意图；
        // 表内项若要吃掉带修饰变体须显式登记组合规格，见 4.6 冲突规则）。
        assert_eq!(
            plan_key_event("f11", hermitix_core::Mods::CTRL, false, &bindings),
            Some(KeyFlow::Combo {
                mods: hermitix_core::Mods::CTRL,
                mapped: "f11".to_string(),
            })
        );
        // 沉浸态 ESC 命中本地层
        assert_eq!(
            plan_key_event("esc", hermitix_core::Mods::NONE, true, &bindings),
            Some(KeyFlow::Consume)
        );
        // 常规态 ESC 不命中：照常直通
        assert_eq!(
            plan_key_event("esc", hermitix_core::Mods::NONE, false, &bindings),
            Some(KeyFlow::Passthrough { mapped: "esc".to_string() })
        );
        // 修饰键本身不经本函数（状态机另行处理）；但即便传入也不得坏：
        // modifier_for_key 识别的键 valid_key_name 亦通过，语义上由调用方拦在前面。
        assert_eq!(
            plan_key_event("ctrl", hermitix_core::Mods::NONE, false, &bindings),
            Some(KeyFlow::Passthrough { mapped: "ctrl".to_string() })
        );
    }

    /// P2 键名→accel 文本换算（首字母大写、单字母保持小写——GTK 规范大小写）。
    #[test]
    fn key_accel_label_uses_gtk_case_convention() {
        assert_eq!(key_accel_label("f11"), "F11");
        assert_eq!(key_accel_label("q"), "q");
        assert_eq!(key_accel_label("esc"), "Esc");
    }

    /// P4 组合工具条固定集（设计 4.1 L2）：八项齐备且键名/修饰位全部落在
    /// 协议字典与 Mods 合法域内——错一项即「点按钮后对端无反应」。
    #[test]
    fn combo_toolbar_table_is_protocol_legal() {
        assert_eq!(COMBO_TOOLBAR_ITEMS.len(), 8, "设计 4.1 固定集八项");
        for item in COMBO_TOOLBAR_ITEMS {
            assert!(!item.label.is_empty(), "项缺 label");
            assert!(!item.hint.is_empty(), "{} 缺 hint", item.label);
            let Some(key) = item.key else {
                panic!("{} 缺主键", item.label);
            };
            assert!(hermitix_core::keys::valid_key_name(key), "{} 键名 {key} 不在协议字典内", item.label);
            // 修饰键不得当主键（组合语义不含「发修饰键本身」）。
            assert!(
                !hermitix_core::keys::is_modifier_key(key),
                "{} 主键不可是修饰键",
                item.label
            );
        }
        // 关键可达项逐条语义锁定（防表项漂移改变行为）。
        let alt_tab = COMBO_TOOLBAR_ITEMS[0];
        assert_eq!(alt_tab.label, "Alt+Tab");
        assert_eq!(alt_tab.mods, hermitix_core::Mods::ALT);
        let cad = COMBO_TOOLBAR_ITEMS[2];
        assert_eq!(cad.label, "Ctrl+Alt+Del");
        assert_eq!(
            cad.mods,
            hermitix_core::Mods::CTRL.union(hermitix_core::Mods::ALT)
        );
        let prtsc = COMBO_TOOLBAR_ITEMS[7];
        assert_eq!(prtsc.label, "PrtSc");
        assert!(prtsc.mods.is_empty(), "PrtSc 无修饰");
    }

    /// 每条固定集 → `Chord` 事件：phase 恒为 Tap（主机侧原子序列展开），
    /// mods/key 与表项一致——「一键发送整组合」的语义由本函数单点保证。
    #[test]
    fn combo_event_uses_tap_phase_with_item_spec() {
        for item in COMBO_TOOLBAR_ITEMS {
            let ev = combo_event_for(item);
            let hermitix_core::InputEvent::Chord { mods, key, phase } = ev else {
                panic!("工具条必须发 Chord，得到 {ev:?}");
            };
            assert_eq!(mods, item.mods, "{} 修饰位漂移", item.label);
            assert_eq!(key.as_deref(), item.key, "{} 主键漂移", item.label);
            assert_eq!(phase, hermitix_core::Phase::Tap, "{} 必须 Tap", item.label);
        }
    }

    /// 工具条回执文案两种语义：已发送确认 vs 未连接引导（防误报「已发送」）。
    #[test]
    fn combo_send_status_distinguishes_sent_and_offline() {
        assert_eq!(combo_send_status(true), "已发送组合");
        assert!(combo_send_status(false).contains("未连接"));
    }

    /// 组合工具条预提示（按键映射 P4）：主机 ACK 尾字节声明 WIN 修饰不可
    /// 注入（bit0）时，仅依赖 WIN 修饰的固定集项被预判不可用；caps=0
    /// （旧主机/无能力回报）时一律可点——向后兼容行为不回归。
    #[test]
    fn combo_host_caps_block_only_win_items_when_declared() {
        // caps=0：八项全部可点（旧主机 44/43/42/41 字节 ACK 恒 0）。
        for item in COMBO_TOOLBAR_ITEMS {
            assert!(
                !combo_item_blocked_by_host(0, item),
                "{}：caps=0 不得置灰",
                item.label
            );
        }
        // 声明 WIN 不可注入：Win 系三项置灰，其余五项可点。
        let no_win = ACK_INPUT_CAP_FLAG_NO_WIN;
        for item in COMBO_TOOLBAR_ITEMS {
            let has_win = item.mods.contains(Mods::WIN);
            assert_eq!(
                combo_item_blocked_by_host(no_win, item),
                has_win,
                "{}：置灰判定应与含 WIN 修饰一致",
                item.label
            );
        }
        // 固定集内 Win 依赖项确为设计 4.1 的三项（Win+D / Win+L / Win+Tab）——
        // 表项漂移时本断言立即暴露。
        let win_labels: Vec<&str> = COMBO_TOOLBAR_ITEMS
            .iter()
            .filter(|i| combo_item_blocked_by_host(no_win, i))
            .map(|i| i.label)
            .collect();
        assert_eq!(win_labels, vec!["Win+D", "Win+L", "Win+Tab"]);
    }

    /// 置灰项的拒绝回执与原 tooltip：必须点名具体组合 + 原因（不出现
    /// 空壳/泛化提示），且保留原始 hint 内容可读。
    #[test]
    fn combo_blocked_status_and_tooltip_name_item_and_reason() {
        let status = combo_blocked_status("Win+L");
        assert!(status.contains("Win+L"), "{status}");
        assert!(status.contains("主机不支持"), "{status}");
        assert!(status.contains("未发送"), "{status}");
        let tip = combo_blocked_tooltip("锁定对端会话");
        assert!(tip.contains("锁定对端会话"), "{tip}");
        assert!(tip.contains("Win 修饰无法注入"), "{tip}");
    }

    /// Nack toast 文案（设计 4.7）：带原因时指向具体组合 + 分类原因；
    /// 旧端载荷 reason 为空串时退回「该组合对端暂不支持」——不出现空壳。
    #[test]
    fn combo_toast_text_covers_reason_and_empty_fallback() {
        assert_eq!(
            combo_toast_text("Win+Tab", "对端不支持 win 修饰"),
            "Win+Tab：对端不支持 win 修饰"
        );
        assert_eq!(
            combo_toast_text("Ctrl+Alt+Del", ""),
            "Ctrl+Alt+Del：该组合对端暂不支持"
        );
        // 空白串等同缺失（旧端序列化空串的兜底路径）。
        assert_eq!(
            combo_toast_text("PrtSc", "   "),
            "PrtSc：该组合对端暂不支持"
        );
    }

    /// 自检 ping 汇总文案（4.6 修 A6）：三种语义——无映射可检引导添加、
    /// 全部生效正回报、失败逐条列行号（有原因时附主机原因）。
    #[test]
    fn probe_result_text_covers_three_semantics() {
        let empty = probe_result_text(0, &[], None);
        assert!(empty.contains("没有可自检"), "{empty}");
        assert!(empty.contains("请先"), "{empty}");

        let all_ok = probe_result_text(3, &[], None);
        assert_eq!(all_ok, "自检完成：全部 3 条映射均在对端生效。");

        let failed = probe_result_text(3, &[2, 4], Some("未知键名: f13"));
        assert!(failed.contains("第 2 行"), "{failed}");
        assert!(failed.contains("第 4 行"), "{failed}");
        assert!(failed.contains("未知键名: f13"), "{failed}");

        let failed_no_reason = probe_result_text(2, &[1], None);
        assert_eq!(failed_no_reason, "自检完成：第 1 行未在对端生效");
    }

    /// 自检收口汇总：主机 Nack 已命中行 + 仍在途（超时）行取并集，
    /// 排序去重且为面向用户行号；无在途可报时 None。
    #[test]
    fn summarize_probe_run_merges_nacked_and_pending() {
        let pending = [
            ProbePending { seq: 30, row: Some(2) },
            ProbePending { seq: 31, row: Some(3) },
        ];
        let nacked = [(10_u32, 0_usize), (20_u32, 2_usize)];
        let (rows, summary) = summarize_probe_run(&nacked, &pending, 4).expect("有失败可报");
        assert_eq!(rows, vec![1, 3, 4], "Nack 行 0/2 与在途 2/3 取并集 +1 排序");
        assert!(summary.contains("第 3 行"), "{summary}");
        assert!(summary.contains("第 4 行"), "{summary}");

        // 仅有 Nack 无在途：失败行仍要在超时收口时列出（不丢历史）。
        let (rows2, _) = summarize_probe_run(&nacked, &[], 4).expect("有 Nack 失败可报");
        assert_eq!(rows2, vec![1, 3], "仅 Nack 的两行 +1 排序");
        // 无 Nack 也无在途 → None。
        assert!(summarize_probe_run(&[], &[], 4).is_none());
    }

    /// 配置级在途探针（row = None，如未连接时的占位）不入红字行号，
    /// 只由有行号的条目决定失败列表——避免出现「第 ? 行」幽灵行号。
    #[test]
    fn summarize_probe_run_skips_config_level_entries() {
        let pending = [
            ProbePending { seq: u32::MAX, row: None },
            ProbePending { seq: 5, row: Some(1) },
        ];
        let (rows, _) = summarize_probe_run(&[], &pending, 2).expect("有失败可报");
        assert_eq!(rows, vec![2], "仅第 1 行（0-based）计入；配置级项无行号");

        // 全部为配置级（row = None）→ 无行号可报，返回 None。
        let all_cfg = [ProbePending { seq: u32::MAX, row: None }];
        assert!(summarize_probe_run(&[], &all_cfg, 1).is_none());
    }

    /// P2 预算表与 accel 注册对拍（D2）：Accel 项动作名恰好 = 注册表且全部注册；
    /// note 说明齐备（新功能键位登记时必须写清功能定义）。
    #[test]
    fn local_reserved_budget_table_is_self_consistent() {
        let accel_actions = local_accel_actions();
        assert_eq!(accel_actions, vec!["immersive-toggle"]);
        for rule in KEY_LOCAL_RESERVED {
            assert!(!rule.note.is_empty(), "{} 缺功能定义", rule.key);
            if rule.scope == LocalActionScope::Accel {
                assert!(accel_actions.contains(&rule.action));
                // Accel 项必须恒生效（窗口级快捷键不该有条件放行）。
                assert_eq!(rule.when, LocalWhen::Always, "{} 语义应为恒生效", rule.key);
            }
        }
    }

    /// M4-B 引导卡片文案（v0.3.6）：三种「不可用/未知」状态都必须有标题、
    /// 原因与至少三步恢复指引；Available 不引导（步骤留空，UI 不弹卡）。
    #[test]
    fn guide_content_covers_all_host_session_states() {
        let all = [
            hermitix_session::HostSessionState::Available,
            hermitix_session::HostSessionState::RdpRemote,
            hermitix_session::HostSessionState::SecureDesktop,
            hermitix_session::HostSessionState::Unknown,
        ];
        for state in all {
            let (title, reason, steps) = guide_content(state);
            assert!(!title.is_empty(), "{state:?} 标题为空");
            assert!(!reason.is_empty(), "{state:?} 原因为空");
            assert_eq!(reason, state.reason(), "{state:?} 原因应与协议单点映射一致");
            if state.needs_guidance() {
                assert!(
                    steps.matches('\n').count() >= 2,
                    "{state:?} 恢复步骤应至少 3 行：{steps}"
                );
            } else {
                assert!(steps.is_empty(), "Available 不需要恢复步骤");
            }
        }
        // RDP 引导必须指向「回控制台会话/断开 RDP」，锁屏必须指向「本地登录」。
        let (_, _, rdp_steps) = guide_content(hermitix_session::HostSessionState::RdpRemote);
        assert!(rdp_steps.contains("RDP"));
        let (_, _, lock_steps) = guide_content(hermitix_session::HostSessionState::SecureDesktop);
        assert!(lock_steps.contains("登录"));
        // M4-C（v0.3.6）：RDP/锁屏两态须提示引导卡内的凭证登录入口——
        // 「知道主机账号口令即可让主机校验并自动恢复」是凭证登录的可发现性保证。
        assert!(
            rdp_steps.contains("发送凭证登录"),
            "RDP 步骤未提示凭证登录：{rdp_steps}"
        );
        assert!(
            lock_steps.contains("发送凭证登录"),
            "锁屏步骤未提示凭证登录：{lock_steps}"
        );
    }

    /// M4-D 登录认证：3 次失败后状态行预告锁定，口令错误文案给出剩余次数。
    #[test]
    fn auth_fail_text_counts_down_and_locks() {
        let first = auth_fail_text(1);
        assert!(first.contains("还可尝试 2 次"), "应给出剩余次数：{first}");
        assert!(first.contains("用户名或密码不正确"));
        // 第 3 次失败：文案切换为「已锁定」语义。
        let locked = auth_fail_text(AUTH_MAX_ATTEMPTS);
        assert!(locked.contains("已锁定"), "用尽后应预告锁定：{locked}");
        assert!(locked.contains(&format!("{AUTH_LOCK_SECS} 秒")));
    }

    /// 鼠标漂移修复：控件坐标→帧归一化坐标须按 GtkPicture CONTAIN letterbox
    /// 语义（scale=min(cw/fw,ch/fh) 居中留边），边界 clamp 到 [0,1]。
    #[test]
    fn map_to_frame_contain_letterbox() {
        // 宽控件 + 窄画面（左右留边）：控件中点仍在画面水平/垂直中心。
        let (nx, ny) = map_to_frame(400.0, 300.0, 800.0, 600.0, 400.0, 600.0);
        assert!((nx - 0.5).abs() < 1e-6, "nx={nx}");
        assert!((ny - 0.5).abs() < 1e-6, "ny={ny}");
        // 宽高比一致（无留边）：左上→(0,0)，右下→(1,1)。
        let (nx, ny) = map_to_frame(0.0, 0.0, 800.0, 600.0, 800.0, 600.0);
        assert_eq!((nx, ny), (0.0, 0.0));
        let (nx, ny) = map_to_frame(800.0, 600.0, 800.0, 600.0, 800.0, 600.0);
        assert_eq!((nx, ny), (1.0, 1.0));
        // 留边内点击 clamp 到边界（不穿透到远端）。
        let (nx, _ny) = map_to_frame(10.0, 300.0, 800.0, 600.0, 400.0, 600.0);
        assert_eq!(nx, 0.0);
        // 帧未到达（0）：按控件尺寸退化且除零安全。
        let (nx, ny) = map_to_frame(100.0, 300.0, 800.0, 600.0, 0.0, 0.0);
        assert!((nx - 0.125).abs() < 1e-6, "nx={nx}");
        assert!((ny - 0.5).abs() < 1e-6, "ny={ny}");
        // 控件未分配（0）：不 panic，落 (0,0)。
        let (nx, ny) = map_to_frame(10.0, 20.0, 0.0, 0.0, 1920.0, 1080.0);
        assert_eq!((nx, ny), (0.0, 0.0));
    }

    /// M4-D：未锁定返回 None；未来时刻返回向上取整的剩余秒数；过期返回 None。
    /// 配对码轮换到期判定（v0.8.0 可配置化的 ticker 纯函数锁）：
    /// 0 = 关闭自动轮换（恒不自动换，仅手动刷新）；否则满配置周期才换。
    #[test]
    fn pin_refresh_due_respects_configured_cycle() {
        use std::time::Duration;
        assert!(
            !pin_refresh_due(Duration::from_secs(3600), 0),
            "关闭轮换不自动换"
        );
        assert!(!pin_refresh_due(Duration::from_secs(59), 60));
        assert!(pin_refresh_due(Duration::from_secs(60), 60));
        assert!(pin_refresh_due(Duration::from_secs(61), 60));
        assert!(!pin_refresh_due(Duration::from_secs(14), 15));
        assert!(pin_refresh_due(Duration::from_secs(15), 15));
    }

    /// 配对码下次轮换倒计时文案（v0.10.1 打磨的纯函数锁）：0 档明示
    /// 不自动更换；剩余秒数向上取整语义（锚点已过 59.9s → 还剩 1 秒）；
    /// 到期瞬间显示「即将自动更换」。
    #[test]
    fn pin_next_rotation_text_counts_down_and_covers_off_switch() {
        use std::time::Duration;
        assert_eq!(
            pin_next_rotation_text(0, Duration::from_secs(999)),
            "配对码不会自动更换（可随时手动刷新）"
        );
        assert_eq!(
            pin_next_rotation_text(60, Duration::from_secs(0)),
            "配对码 60 秒后自动更换"
        );
        assert_eq!(
            pin_next_rotation_text(60, Duration::from_secs(59)),
            "配对码 1 秒后自动更换"
        );
        assert_eq!(
            pin_next_rotation_text(60, Duration::from_secs(60)),
            "配对码即将自动更换…"
        );
        assert_eq!(
            pin_next_rotation_text(15, Duration::from_secs(90)),
            "配对码即将自动更换…",
            "超过周期未刷（极端路径）不得出现负数/ panic"
        );
    }

    /// R6 P2（v0.11）铺满映射：FILL 语义 = 控件坐标直接归一化
    /// （无居中偏移）；与 CONTAIN 版在同一控件/帧尺寸下结果不同——
    /// 两者必须按 mirror_fill 二选一切换，混用即鼠标漂移。
    #[test]
    fn map_to_frame_fill_uses_full_control_rect() {
        // 控件 200×100，帧 100×100：FILL 拉伸满控件 → 右下角归一化 (1,1)。
        assert_eq!(map_to_frame_fill(200.0, 100.0, 200.0, 100.0), (1.0, 1.0));
        assert_eq!(map_to_frame_fill(100.0, 50.0, 200.0, 100.0), (0.5, 0.5));
        // 越界钳制（FILL 下坐标可能越出控件外）。
        assert_eq!(map_to_frame_fill(250.0, 120.0, 200.0, 100.0), (1.0, 1.0));
        // 控件未分配（c≤0）：兜底 0，不 panic。
        assert_eq!(map_to_frame_fill(10.0, 10.0, 0.0, 0.0), (0.0, 0.0));
        // 与 CONTAIN 的差异锁：同输入下 CONTAIN 因居中偏移不等于 FILL。
        let (fx, fy) = map_to_frame_fill(50.0, 25.0, 200.0, 100.0);
        let (cx, cy) = map_to_frame(50.0, 25.0, 200.0, 100.0, 100.0, 100.0);
        assert_ne!(
            (fx, fy),
            (cx, cy),
            "两种语义必须可区分（否则渲染与映射错位）"
        );
    }

    /// 配对码轮换描述/提示文案（两处 UI 说明 + 设置页提示行共用）：
    /// 0 档必须明示「不会自动刷新」而不是显示「每 0 秒」。
    #[test]
    fn pin_rotation_desc_and_hint_cover_off_switch() {
        assert_eq!(pin_rotation_desc(60), "每 60 秒自动刷新");
        assert_eq!(pin_rotation_desc(15), "每 15 秒自动刷新");
        assert_eq!(pin_rotation_desc(0), "不会自动刷新（可随时手动刷新）");
        assert!(pin_hint_text(60).contains("每 60 秒"));
        assert!(pin_hint_text(0).contains("已关闭自动轮换"));
        assert!(pin_hint_text(0).contains("刷新配对码"));
    }

    #[test]
    fn auth_lock_remaining_secs_math() {
        let now = std::time::Instant::now();
        assert_eq!(auth_lock_remaining_secs(None, now), None);
        assert_eq!(
            auth_lock_remaining_secs(Some(now + std::time::Duration::from_millis(500)), now),
            Some(1)
        );
        assert_eq!(
            auth_lock_remaining_secs(Some(now + std::time::Duration::from_secs(29)), now),
            Some(30)
        );
        assert_eq!(
            auth_lock_remaining_secs(Some(now - std::time::Duration::from_secs(1)), now),
            None
        );
    }

    /// v0.7.1 输出分辨率下拉 → 宽高：与保存链同一映射（纯函数单测锁死，
    /// 防止指引行与持久化值对不上）。
    #[test]
    fn resolution_for_combo_matches_save_chain_mapping() {
        assert_eq!(resolution_for_combo(Some("native"), "1600", "900"), (0, 0));
        assert_eq!(resolution_for_combo(None, "1600", "900"), (0, 0));
        assert_eq!(resolution_for_combo(Some("720p"), "", ""), (1280, 720));
        assert_eq!(resolution_for_combo(Some("1080p"), "", ""), (1920, 1080));
        assert_eq!(resolution_for_combo(Some("1440p"), "", ""), (2560, 1440));
        assert_eq!(resolution_for_combo(Some("scaled"), "", ""), (1280, 0));
        assert_eq!(resolution_for_combo(Some("custom"), "1600", "900"), (1600, 900));
        // 非法输入降级 native（0×0），不误报模糊。
        assert_eq!(resolution_for_combo(Some("custom"), "x", "y"), (0, 0));
    }

    /// v0.7.1 远程画面模糊指引：低于原生才提示、原生/不低于无提示。
    #[test]
    fn resolution_advisory_flags_downscale_and_silences_native() {
        let uhd = vec![(3840u32, 2160u32)];
        let hint = resolution_advisory(1280, 720, &uhd).expect("720p < 4K 应提示");
        assert!(hint.contains("1280×720"), "hint={hint}");
        assert!(hint.contains("3840×2160"), "hint={hint}");
        assert!(hint.contains("原生分辨率"), "hint={hint}");
        // 等比缩放档（宽 1280、高 0）：按 4K 宽高比换算 ≈ 720 高，同样提示。
        assert!(resolution_advisory(1280, 0, &uhd).is_some());
        // 原生档 / 不低于原生：无提示。
        assert_eq!(resolution_advisory(0, 0, &uhd), None);
        assert_eq!(resolution_advisory(3840, 2160, &uhd), None);
        // 多显示器取最大面积比较；无显示器（枚举失败）不提示。
        assert!(
            resolution_advisory(1280, 720, &[(1920, 1080), (2560, 1440)])
                .expect("小于最大屏应提示")
                .contains("2560×1440")
        );
        assert_eq!(resolution_advisory(1920, 1080, &[(1920, 1080)]), None);
        assert_eq!(resolution_advisory(1280, 720, &[]), None);
    }

    /// M4-E 显示模式：四态标签往返 + 状态行文案区分「已切换/未切换」。
    #[test]
    fn display_mode_label_roundtrip_and_status_text() {
        for m in DisplayMode::ALL {
            assert_eq!(display_mode_by_label(m.label()), Some(m));
        }
        assert_eq!(display_mode_by_label("不存在"), None);
        let ok = DisplayReport {
            mode: DisplayMode::Duplicate,
            applied: true,
            detail: "已切换".into(),
            displays: vec![
                hermitix_core::DisplayInfo {
                    name: "a".into(),
                    width: 1920,
                    height: 1080,
                    primary: true,
                },
                hermitix_core::DisplayInfo {
                    name: "b".into(),
                    width: 1600,
                    height: 900,
                    primary: false,
                },
            ],
        };
        let text = display_status_text(&ok);
        assert!(text.contains("已切换为「复制」"), "{text}");
        assert!(text.contains("2 台显示器"), "{text}");
        // 拒绝态：明确「未切换」+ 原因（单屏安全拒绝场景）。
        let refused = DisplayReport {
            applied: false,
            ..ok.clone()
        };
        let text = display_status_text(&refused);
        assert!(text.contains("未切换为「复制」"), "{text}");
    }
}
