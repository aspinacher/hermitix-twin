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

// ui 的keys段（按规则 22 从 ui.rs 拆出）。

// ui 的keys段（按规则 22 从 ui.rs 拆出；原模块级文档保持置顶）。

//! ui 的keys段（按规则 22 从 ui.rs 拆出）。

pub(crate) use super::*;

pub(crate) use crate::autostart;
pub(crate) use crate::i18n::{self, Lang};
pub(crate) use crate::logsink::{self, LogLevel};
pub(crate) use crate::runtime::{
    classify_failure_public, FailKind, Phase, Runtime, UiMessage, VideoSettings,
};
pub(crate) use crate::theme;
pub(crate) use crate::tr;
pub(crate) use crate::tray::TrayHandle;
pub(crate) use crate::trf; // R-166 ✓ P2 带参模板宏 ✓
pub(crate) use crate::updater::{self, UpdatePhase};
pub(crate) use gtk4::prelude::*;
pub(crate) use gtk4::{
    gio, glib, style_context_add_provider_for_display, Align, Application, ApplicationWindow, Box,
    Button, CheckButton, ComboBoxText, CssProvider, Entry, EventControllerKey,
    EventControllerMotion, EventControllerScroll, EventSequenceState, Frame, GestureClick,
    GestureDrag, HeaderBar, Image, Label, ListBox, ListBoxRow, Orientation, Overlay, Paned,
    Picture, PolicyType, Scale, ScrolledWindow, SelectionMode, Spinner, Stack, StackTransitionType,
    Switch, TextView, Window,
};
pub(crate) use hermitix_core::{
    consts, Config, DeviceInfo, DisplayMode, DisplayReport, HostCommand, HostCommandOutcome,
    ModState, Mods, ThemeChoice,
};
pub(crate) use hermitix_crypto::random_pin6;
pub(crate) use hermitix_discovery::{local_ip, Advertiser, Discoverer};
pub(crate) use hermitix_session::{
    HostSessionState, TrustLevel, TrustStore, ACK_INPUT_CAP_FLAG_NO_WIN,
};
pub(crate) use std::cell::{Cell, RefCell};
pub(crate) use std::collections::BTreeMap;
pub(crate) use std::rc::Rc;
pub(crate) use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
pub(crate) use std::sync::Arc;
pub(crate) use std::time::Duration;

/// 页面标识（Stack 子项名）。v0.4.0：远程协助 / 设备 / 设置 / 观看
/// （观看为会话态，不进导航；主机模式收敛进远程协助页「远程协助本机」区）。
pub(crate) const PAGE_RA: &str = "ra";
pub(crate) const PAGE_DEV: &str = "dev";
pub(crate) const PAGE_SET: &str = "set";
pub(crate) const PAGE_WATCH: &str = "watch";

/// 客户端侧页面（远程协助/设备）：设备发现定时器只在侧边栏客户端页生效。
pub(crate) fn is_client_page(page: &str) -> bool {
    page == PAGE_RA || page == PAGE_DEV
}

/// 配对码轮换到期判定（纯函数，单测覆盖；v0.8.0 起周期可配置）：
/// `secs = 0` 表示用户关闭了自动轮换（仅手动「刷新配对码」换码），
/// 恒不自动换；否则距锚点满一个配置周期才换。
pub(crate) fn pin_refresh_due(anchor_elapsed: std::time::Duration, secs: u64) -> bool {
    secs > 0 && anchor_elapsed >= std::time::Duration::from_secs(secs)
}

/// 配对码「下次轮换倒计时」文案（纯函数，单测覆盖；v0.10.1 打磨：
/// 轮换周期可预期化——用户看得见还要等几秒才换码，不在输码中途被偷换）：
/// `secs = 0` = 已关闭自动轮换；否则按锚点已过时间算剩余秒（向上取整）。
pub(crate) fn pin_next_rotation_text(secs: u64, elapsed: std::time::Duration) -> String {
    if secs == 0 {
        return "配对码不会自动更换（可随时手动刷新）".to_string();
    }
    let remaining = secs.saturating_sub(elapsed.as_secs());
    if remaining == 0 {
        "配对码即将自动更换…".to_string()
    } else {
        trf!("pin.rotation_in", &[("s", &remaining.to_string())])
    }
}

/// 设置页「配对码轮换周期」提示行文案（档位切换即时刷新）：说明当前
/// 档位语义与在途影响（改档只影响下一次到期，已展示码不变）。
pub(crate) fn pin_hint_text(secs: u64) -> String {
    if secs == 0 {
        "已关闭自动轮换：配对码固定不变，仅可在远程协助页点「刷新配对码」手动更换。".to_string()
    } else {
        trf!("pin.rotation_desc", &[("s", &secs.to_string())])
    }
}

/// 配对码轮换档位的人话描述（UI 两处说明共用；0 = 已关闭自动轮换）：
/// 秒值本身即用户所见档位，格式统一「每 N 秒自动刷新」。
pub(crate) fn pin_rotation_desc(secs: u64) -> String {
    if secs == 0 {
        "不会自动刷新（可随时手动刷新）".to_string()
    } else {
        trf!("pin.rotation_short", &[("s", &secs.to_string())])
    }
}

/// 互信但当前离线设备的下拉 id 前缀（选中=提示等待对方开启共享，无手动输入兜底）。
pub(crate) const COMBO_TRUSTED_PREFIX: &str = "trusted:";

/// 静态主机（F-DIS-003）的下拉 id 前缀。id 形如 `static:{addr}:{port}`；
/// 选中即装配 `selected_host`（port 取静态主机登记值），连接链与发现主机同构。
pub(crate) const COMBO_STATIC_PREFIX: &str = "static:";

/// 静态主机下拉 id 编码（纯函数，单测覆盖）：addr 含 IPv6 冒号，
/// 用最后一维端口定界——`static:{addr}:{port}`，解析按 rsplit_once。
pub(crate) fn static_combo_id(addr: &str, port: u16) -> String {
    format!("{COMBO_STATIC_PREFIX}{addr}:{port}")
}

/// 静态主机下拉 id 解码（纯函数，单测覆盖）：成功返回 (addr, port)；
/// 非法端口返回 None（防御手改配置文件）。
pub(crate) fn parse_static_combo_id(id: &str) -> Option<(String, u16)> {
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

/// 持久化的客户端窗口模式 → 运行时沉浸态（v0.44.0 接通）。
///
/// 没有这个映射，「设置页选了模式」与「进观看页的实际形态」就是断的——
/// 用户设了不生效，属于静默失败（本项目纪律：不静默）。
pub fn immersive_from_window_mode(mode: hermitix_core::WindowMode) -> ImmersiveMode {
    match mode {
        hermitix_core::WindowMode::Fullscreen => ImmersiveMode::Fullscreen,
        hermitix_core::WindowMode::Borderless => ImmersiveMode::Borderless,
        hermitix_core::WindowMode::Window => ImmersiveMode::Windowed,
    }
}
impl ImmersiveMode {
    /// 是否沉浸态（需要收束界面 chrome）。
    pub fn is_immersive(self) -> bool {
        !matches!(self, ImmersiveMode::Windowed)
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
    pub(crate) fn matches(&self, mods: hermitix_core::Mods, name: &str, immersive: bool) -> bool {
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
    Combo {
        mods: hermitix_core::Mods,
        mapped: String,
    },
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
                Some(KeyFlow::Combo {
                    mods: target.mods,
                    mapped,
                })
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
pub(crate) fn install_combo_recorder(
    app: &AppRef,
    button: &Button,
    slot: &Label,
    idle_label: &str,
) {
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
            let combo = hermitix_core::KeyCombo {
                mods,
                key: Some(name),
            };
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
                slot.set_text(&tr!("keymap.cancelled"));
                slot.set_css_classes(&["muted"]);
                return;
            }
            armed.set(true);
            button.set_label(&tr!("keymap.recording"));
            slot.set_text(&tr!("keymap.press_prompt"));
            slot.set_css_classes(&["muted"]);
        });
    }
}

/// 生效键表 Popover（P3，方案 4.6）：core `key_name_table` 全表 → 双列
/// ListBox（协议键名 + 中文展示名），行点击把键名写入 `slot` 标签。
pub(crate) fn build_key_table_popover(
    parent: &impl IsA<gtk4::Widget>,
    slot: &Label,
) -> gtk4::Popover {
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
    trf!("combo.blocked_status", &[("label", label)])
}

/// 置灰项的 tooltip（纯函数，单测覆盖）：保留原始组合说明，追加预判原因——
/// 键盘/tooltip 用户同样能读到「为什么点不了」。
pub(crate) fn combo_blocked_tooltip(hint: &str) -> String {
    trf!("combo.blocked_hint", &[("hint", hint)])
}

/// 组合 Nack toast 文案（设计 4.7，纯函数，单测覆盖)：主机拒绝某条固定集
/// 组合（未知目标键/不支持该组合）时，3 秒非模态提示指向具体按钮 + 原因。
/// 原因缺失（旧端载荷 reason 为空串）时退回分类文案——不出现空壳提示。
pub(crate) fn combo_toast_text(label: &str, reason: &str, code: u16) -> String {
    let base = if reason.trim().is_empty() {
        trf!("combo.nack_status", &[("label", label)])
    } else {
        format!("{label}：{reason}")
    };
    // R-29：主机 Nack 带的稳定错误码一并呈现（码 + 登记名），用户可据此反馈。
    match error_code_suffix(code) {
        Some(suffix) => format!("{base}（{suffix}）"),
        None => base,
    }
}

/// 稳定错误码 → 用户可见后缀（`0xA002 PERMISSION_DENIED`）；码为 0 或未登记 → None。
pub(crate) fn error_code_suffix(code: u16) -> Option<String> {
    if code == 0 {
        return None;
    }
    match hermitix_core::error_codes::name_of(code) {
        Some(name) => Some(format!("0x{code:04X} {name}")),
        None => Some(format!("0x{code:04X}")),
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
        return trf!("probe.all_ok", &[("n", &total.to_string())]);
    }
    let rows: Vec<String> = failed_rows
        .iter()
        .map(|r| trf!("keymap.row_n", &[("r", &r.to_string())]))
        .collect();
    match reason {
        Some(r) => trf!(
            "probe.some_failed",
            &[("rows", &rows.join("、")), ("reason", r)]
        ),
        None => trf!("probe.some_failed_noreason", &[("rows", &rows.join("、"))]),
    }
}

/// 自检 ping 汇总采集（纯函数，单测覆盖）：输入 = 主机 Nack 已命中的
/// (seq, 行号) 对 + 仍未回执的 pending 序列；输出 = 失败行号（排序去重，
/// 已 +1 为面向用户行号）+ 汇总文案。`None` = 无在途探针可报。
pub fn summarize_probe_run(
    nacked: &[(u32, usize, u16)],
    pending: &[ProbePending],
    total: usize,
) -> Option<(Vec<usize>, String)> {
    if nacked.is_empty() && pending.is_empty() {
        return None;
    }
    let mut rows: Vec<usize> = nacked.iter().map(|(_, row, _)| row + 1).collect();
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
    // R-29：把 Nack 带的稳定错误码带进汇总（用户要看到「为什么没生效」）。
    let code_suffix = nacked
        .iter()
        .map(|(_, _, code)| *code)
        .find(|code| *code != 0)
        .and_then(error_code_suffix)
        .map(|s| format!("（{s}）"));
    let summary = probe_result_text(total, &rows, code_suffix.as_deref());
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
    pub(crate) seq: u32,
    /// 视图行号（0-based；1 = 第 2 行）。None = 不归属任何具体条目。
    pub(crate) row: Option<usize>,
}

/// 自检 ping 运行时状态：在途探针序列 + 超时判定的截止时刻。
#[derive(Debug, Clone)]
pub(crate) struct ProbeRun {
    /// 全部在途探针（seq → 视图行号）。主机 Nack/客户端超时后逐条出队。
    pub(crate) pending: Vec<ProbePending>,
    /// 已收到明确 Nack 的探针（seq → 视图行号）：供收口时汇总全部失败行，
    /// 避免「最后一条 Nack 覆盖前几条」导致列表只显示一行。
    pub(crate) nacked: Vec<(u32, usize, u16)>,
    /// 全部探针发完的时刻；超过 PROBE_TIMEOUT 仍无回执的条目记「未生效」。
    pub(crate) started: std::time::Instant,
    /// 本次自检的映射总条数（汇总文案用：N 条中 M 条未生效）。
    pub(crate) total: usize,
}

/// 自检 ping 超时（ms）：主机回执走 UDP 尽力而为通道，局域网往返远低于此；
/// 取 2s 兼顾慢主机（LogonUserW/tscon 之类的桌面切换）/丢包容忍度。
pub(crate) const PROBE_TIMEOUT_MS: u64 = 2000;

/// 互信设备行数据（v0.4.0 设备页主区行模型；与 trusted_list 行一一对应）。
#[derive(Debug, Clone)]
pub(crate) struct TrustedEntry {
    /// 设备展示名（信任库记录名；也是发现列表按名匹配的依据）。
    pub(crate) name: String,
    /// 公钥指纹（信任库 key；展示取前 8 位）。
    pub(crate) fingerprint: String,
    /// 凭证登录授权账号（配置授权记录按设备名匹配；无授权 = 仅 TOFU 互信）。
    pub(crate) user: Option<String>,
    /// 首次互信时间（Unix 秒）。
    pub(crate) first_seen: u64,
    /// 信任等级（v0.4.3）：设备页徽标 + Legacy 灰显判定。
    pub(crate) level: TrustLevel,
    /// 撤销墓碑（协议 §9 / R-24）：被撤销的记录仍展示，但徽标改为「已撤销」。
    pub(crate) revoked: bool,
    /// 授权位（协议 §12，R-28）：主机侧按它放行输入/音频/管理——设备页要能看见。
    pub(crate) permissions: u8,
    /// 控制授权到期时间（Unix 秒；0 = 不过期）。协议 §12 访客授权过期。
    pub(crate) expires_at: u64,
}

/// 互信设备行文案（纯函数，单测覆盖）：名称 + 指纹前缀 + 授权账号（如有）。
/// v0.4.3：附带信任等级徽标（互信/凭证/旧版记录）——快速通道资格一眼可辨；
/// Legacy 行由调用方另加灰显样式（`legacy-row`），不进本纯函数。
/// 在线态由调用方在行内另起一行标注（随发现刷新变化，不进本纯函数）。
pub(crate) fn trusted_row_text(entry: &TrustedEntry) -> String {
    let mut text = format!(
        "🔒 {} · {} · {}",
        entry.name,
        entry.fingerprint,
        entry.level.label()
    );
    if let Some(user) = &entry.user {
        text.push_str(&trf!("cred.account", &[("user", &user.to_string())]));
    }
    text
}

/// UI 全局状态。
/// 信任库文件缓存：(mtime, len, 解析出的基础条目)。
pub(crate) type TrustCacheEntry = Option<(Option<std::time::SystemTime>, u64, Vec<TrustedEntry>)>;
