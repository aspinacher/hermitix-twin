//! 主界面（GTK4）：页面族/设置页/会话动作。
//! 实现按规则 22（单代码文件 ≤800 行）拆到 `ui/` 子模块，公开路径不变。

use self::host_clients::*;
use self::input::*;
use self::keys::*;
use crate::{tr, trf};

pub(crate) struct App {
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
    ///
    /// 此时 `send_host_command` 必然返回「会话未建立」。把意图存下来，
    /// 等 `UiMessage::Secured`（握手完成）再发，首连即可生效，
    /// 不必让用户重连。
    pending_monitor: RefCell<Option<u32>>,
    /// 的按键泄漏到主机桌面。设置页开关；实际安装由 runtime 在会话
    /// 建立时调用 `game_mode::install`。
    game_mode_on: Cell<bool>,
    /// 游戏模式退出组合键（用户可配置，如 ctrl+alt+shift+q）。
    /// 空 = 用默认值。
    game_exit_combo: RefCell<String>,
    /// 当前页（供发现定时器与键鼠回传门控）。
    page: Cell<&'static str>,
    /// 主机模式（共享本机屏幕）是否开启：分享本机页开关的唯一事实源
    /// （设置页只放导航提示，不再放第二个开关）。会话级、不持久化——重启后默认仍是观看端。
    host_mode: Cell<bool>,

    /// 驱动状态容器（装在底部状态栏里，不占主内容区）。
    driver_status_bar: Box,

    /// 卡片容器（Overlay 顶层，默认隐藏）。
    guide_card: Box,
    /// 卡片标题（「主机桌面当前不可用」等）。
    guide_title: Label,
    /// 一句话原因（HostSessionState::reason 直出）。
    guide_reason: Label,
    /// 恢复步骤（guide_content 纯函数产物）。
    guide_steps: Label,
    /// 锁屏/登录画面」）。无截图时不显示。
    guide_screen: gtk4::Picture,
    /// 「返回主机列表」：结束本次连接回主机库，恢复后重连。
    guide_retry: Button,
    /// 「知道了」：仅当前会话收起卡片（主机状态未变，画面仍会持续告警）。
    guide_dismiss: Button,
    guide_capture: Button,
    /// 设置页「配对码轮换周期」提示行弱引用（档位切换即刷新文案；
    /// 页面未构建 = None）。
    host_pointer_hint: RefCell<Option<Label>>,
    pin_rotation_hint: Label,
    /// R6 P2（v0.11）复制模式：客户端画面铺满开关（主机 FrameMeta.mirror
    /// 驱动；true = 铺满拉伸 + 输入映射同步切铺满算法）。
    mirror_fill: std::cell::Cell<bool>,
    /// 观看页复制模式提示行（「复制模式·画面已铺满」/空）。
    mirror_hint: Label,
    /// 当前引导卡片对应的主机会话状态（LoginReport 到达时卡片已收起可重弹）。
    guide_state: RefCell<Option<HostSessionState>>,

    // ---- 顶栏实时状态（充分利用标题栏：App 名 + 角色状态 chip）----
    header_status: Label,
    session_role_status: Label,

    /// 主机推流统计行（mono；原主机页控件，现挂分享本机页卡片底部）。
    host_stats: Label,
    /// 设置页「当前生效编码器」实况行（R4：推流中随每秒统计由运行时上报刷新）。
    effective_encoder: Label,
    /// 设置页「HDR 桌面」实况行（R1 P1：推流中随每秒统计由运行时上报刷新）。
    hdr_state: Label,

    // ---- 客户端页控件 ----
    // （界面重构 R203：连接入口全应用唯一——候选池 + 配对码表单都在连接页。）
    ra_device_combo: ComboBoxText,
    /// 互信设备列表（设备页：TOFU 信任库 + 授权记录管理）。
    trusted_list: ListBox,
    /// 互信设备行数据快照（与 trusted_list 行一一对应）。
    /// 列表每 3s 随发现刷新重建，行内存 DeviceInfo 会失效，故镜像一份纯数据。
    trusted_snapshots: RefCell<Vec<TrustedEntry>>,
    /// 设备页据此标注「正在看本机画面」的行，并把删除按钮升级为「撤销并断开」。
    host_clients: RefCell<Vec<crate::runtime::HostClientInfo>>,
    client_error: Label,
    /// 连接页：6 位配对码。
    ra_pin_entry: Entry,
    connect_btn: Button,
    connect_spinner: Spinner,
    client_audio: CheckButton,
    /// 连接页：发现状态行（发现中/无可用主机/已发现 N 台/发现失败）。
    ra_disc_status: Label,
    /// 连接页：发现轮询计数（前两轮仍空 = 发现中，避免秒级误报无主机）。
    ra_polls: Cell<u32>,
    /// 分享本机：共享开关（开启=启动主机，生成配对码）。
    ra_host_switch: Switch,
    /// 分享本机：识别码/配对码卡（host_mode 开启才可见）。
    ra_host_code: Box,
    /// 本机识别码（设备名 + 地址；等宽字体）。
    ra_host_ident: Label,
    /// 本机配对码（大字居中；复制按钮一并提供）。
    ra_host_pin: Label,
    /// 分享本机状态行（等待连接/启动失败/已连接摘要）。
    ra_host_status: Label,
    /// 复制配对码（分享本机页）。
    ra_host_copy_pin: Button,
    /// 复制识别码/地址（分享本机页）。
    ra_host_copy_ip: Button,
    /// 对下一个客户端生效；自动轮换（周期见 config.pin_refresh_secs）也走同一入口。
    ra_host_refresh_pin: Button,
    /// 停止共享（分享本机页）。
    ra_host_stop: Button,
    /// 协议 §12：接管请求提示（标签 + 允许/拒绝 + 容器；默认隐藏）。
    takeover_box: Box,
    takeover_label: Label,
    takeover_allow: Button,
    takeover_deny: Button,
    /// 连接页空候选提示（候选池一台都没有时显示；有条目即隐藏）。
    conn_empty_hint: Label,
    /// 左侧导航（连接/分享本机/设备/设置）。
    nav_list: ListBox,
    /// 侧栏底部「回到观看」chip：会话进行中且不在观看页时显示（R203 解锁切页）。
    watch_return_btn: Button,
    /// 程序侧同步导航选中态时为真：屏蔽 row_selected 回调防重入。
    nav_syncing: Cell<bool>,
    /// 程序侧恢复设备列表选中态时为真：屏蔽 row_selected 的跳页/预填副作用。
    dev_syncing: Cell<bool>,
    /// 连接页下拉候选签名（device_combo_signature 上次值）：
    /// 3s 发现刷新时签名未变则跳过重建，避免开展中的下拉被抽换。
    ra_combo_sig: RefCell<String>,
    /// 互信列表重建签名：3s 发现刷新内容未变则跳过整表重建（防行闪烁与焦点丢失）。
    trusted_sig: RefCell<String>,
    /// 信任库文件缓存（mtime, len, 解析出的基础条目）：文件未变不重读磁盘。
    trust_cache: RefCell<TrustCacheEntry>,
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
    feedback_serial: Cell<u64>,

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
    /// 自动应用（不打断正在进行的共享/观看）。stop_session 出口消费。
    pending_auto_apply: RefCell<bool>,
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
    /// 1s ticker 距锚点 ≥ 配置周期（pin_refresh_secs；0=关闭）即自动换新码。None = 共享未开启。
    pin_refresh_anchor: Cell<Option<std::time::Instant>>,
    /// 观看页「收到的画面持续纯色」识别起始时刻（None = 当前画面非纯色）。
    watch_uniform: RefCell<Option<std::time::Instant>>,
    /// 纯色画面提示是否已发出（恢复后复位，允许下次再提示）。
    watch_uniform_hint: Cell<bool>,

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
        self.i18n_refresh
            .borrow_mut()
            .push(std::boxed::Box::new(set));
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
                        Err(tr!("err.not_connected"))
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
                    pending.push(ProbePending {
                        seq,
                        row: Some(row),
                    });
                    sent += 1;
                }
                None => {
                    // 未连接 / 发送失败：该条以哨兵 seq 入表，由超时路径记「未生效」。
                    tracing::debug!("自检探针未送出（第 {} 行）", row + 1);
                    pending.push(ProbePending {
                        seq: u32::MAX,
                        row: Some(row),
                    });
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
            &trf!(
                "st.probe_sent",
                &[
                    ("s", &sent.to_string()),
                    ("t", &cfg.keybindings.len().to_string())
                ]
            ),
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
    fn on_input_nack(self: &AppRef, seq: u32, reason: &str, code: u16) {
        // 组合工具条优先（P4）：seq 命中在途组合 → 3 秒 toast + 状态行
        // （设计 4.7「该组合对端暂不支持」）；未命中再走自检探针与日志。
        if let Some(item_label) = self.take_combo_sent(seq) {
            let text = combo_toast_text(&item_label, reason, code);
            self.set_combo_status(&text);
            self.show_combo_toast(&text);
            logsink::push_ui(LogLevel::Warn, &format!("组合工具条拒绝：{text}"));
            return;
        }
        let hit = self.probe_run.borrow_mut().as_mut().and_then(|run| {
            let pos = run.pending.iter().position(|p| p.seq == seq)?;
            let p = run.pending.remove(pos);
            let row = p.row;
            if let Some(r) = row {
                run.nacked.push((p.seq, r, code));
            }
            Some(row)
        });
        let Some(row0) = hit.flatten() else {
            let suffix = error_code_suffix(code)
                .map(|s| format!("（{s}）"))
                .unwrap_or_default();
            logsink::push_ui(
                LogLevel::Warn,
                &trf!(
                    "st.input_nack",
                    &[("seq", &seq.to_string()), ("r", reason), ("x", &suffix)]
                ),
            );
            return;
        };
        // 命中探针：记入 nacked（收口汇总会列出全部失败行），其余在途继续等回执。
        let remaining = self
            .probe_run
            .borrow()
            .as_ref()
            .map(|r| r.pending.len())
            .unwrap_or(0);
        let total = self
            .probe_run
            .borrow()
            .as_ref()
            .map(|r| r.total)
            .unwrap_or(0);
        let summary = probe_result_text(total, &[row0 + 1], Some(reason));
        self.set_probe_status(&summary);
        logsink::push_ui(
            LogLevel::Warn,
            &trf!(
                "st.keymap_row",
                &[("n", &(row0 + 1).to_string()), ("s", summary.as_str())]
            ),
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

/// 重发一次浏览查询（轮询 3s × 5 = 15s）。依据 mdns-sd 0.22 标准语义：
/// 监听流在首次解析后静默（对端主机记录恒定不变），不重查则活主机
/// 在 DEVICE_TIMEOUT_MS（30s）后被判死——用户实机「断开连接后看不到
const REQUERY_EVERY_POLLS: u32 = 5;

mod app_build;
#[allow(unused_imports)] // 供 ui/tests_* 经 super::super::* 取用
pub(crate) use self::app_build::*;
mod widgets;
#[allow(unused_imports)] // 供 ui/tests_* 经 super::super::* 取用
pub(crate) use self::widgets::*;
mod app_connect;
mod app_panel;
#[allow(unused_imports)] // 供 ui/tests_* 经 super::super::* 取用
pub(crate) use self::app_connect::*;
mod app_runtime;
mod app_session;

// ---------------------------------------------------------------- 自动更新（线程侧）

// 设备页与设备列表层（按规则 22 拆出；公开路径经 re-export 不变）。
mod watch_panel;
#[allow(unused_imports)] // 供 ui/tests_* 经 super::super::* 取用
pub(crate) use self::watch_panel::*;

// 连接页与分享本机页（界面重构 R203：原 ra_panel 双卡按「一页一事」拆开）。
mod connect_panel;
#[allow(unused_imports)] // 供 ui/tests_* 经 super::super::* 取用
pub(crate) use self::connect_panel::*;
mod host_panel;
#[allow(unused_imports)] // 供 ui/tests_* 经 super::super::* 取用
pub(crate) use self::host_panel::*;

mod diagnostics;
#[allow(unused_imports)] // 供 ui/tests_* 经 super::super::* 取用
pub(crate) use self::diagnostics::*;

#[allow(unused_imports)] // 供 ui/tests_* 经 super::super::* 取用
mod settings_helpers;
pub(crate) use self::settings_helpers::*;
mod devices_panel;
mod devices_panel_helpers;
mod permission_switch;
#[allow(unused_imports)] // 供 ui/tests_* 经 super::super::* 取用
pub(crate) use self::devices_panel::*;
pub(crate) use self::devices_panel_helpers::*;
pub(crate) use self::permission_switch::*;

// ---------------------------------------------------------------- P4 观看页

// ---------------------------------------------------------------- 辅助

/// 步骤对齐《远程连接与桌面会话设计》§8 引导层与 §12 M4-B：恢复主机桌面显示 /
/// 回到控制台会话 / 勿锁屏。Available 不需要引导（步骤留空，UI 不弹卡）。
pub fn guide_content(state: HostSessionState) -> (String, String, String) {
    match state {
        HostSessionState::Available => (
            tr!("guide.title_ok"),
            HostSessionState::Available.reason().to_string(),
            String::new(),
        ),
        HostSessionState::RdpRemote => (
            tr!("guide.title_unavail"),
            HostSessionState::RdpRemote.reason().to_string(),
            tr!("guide.steps_rdp"),
        ),
        HostSessionState::SecureDesktop => (
            tr!("guide.title_unavail"),
            HostSessionState::SecureDesktop.reason().to_string(),
            tr!("guide.steps_secure"),
        ),
        HostSessionState::Unknown => (
            tr!("guide.title_unknown"),
            HostSessionState::Unknown.reason().to_string(),
            tr!("guide.steps_unknown"),
        ),
    }
}

/// 双机等同自动化取码通道（**仅调试构建**）：显式设置 `HT_DUMP_PIN` 环境变量
/// 时把主机当前生效配对码写到数据目录 `pin.txt`（`HERMITIX_DATA_DIR` 治理下，
/// 绝不落系统盘/用户目录）。正式发布构建经 `cfg(debug_assertions)` 整体剔除——
/// 配对码不落盘是口令纪律，release 二进制中不存在此代码路径；同机双实例 e2e
/// 走 debug 构建（见 scripts/dual_instance_e2e.ps1）。失败仅记日志，不阻断
/// 开共享流程（e2e 缺此文件时报错可读）。
#[cfg(debug_assertions)]
#[cfg(debug_assertions)]

/// 「本机回环」条目只用于同机双实例测试（**仅调试构建**）：显式设置
/// 用户实机反馈正式列表里出现「本机回环（同机测试）」即本机条目，被当作
/// 本机过滤失效）。正式发布构建恒 false，release 二进制无此入口。
#[cfg(debug_assertions)]

/// 正式发布构建：回环条目入口整体剔除，恒 false（编译期内联，零开销）。
#[cfg(not(debug_assertions))]
#[inline]
fn loopback_entry_visible() -> bool {
    false
}

// 按键映射 P3：键名合法性（`valid_key_name`）与文本解析（`parse_binding_text`）
// 已上收 hermitix-core（keys/keybinding 模块）——本文件旧副本已删除，
// 采集、配置校验、注入三方共用 core 单一数据源（防两份键名表漂移）。

/// 设置页显卡候选项（Windows 实测 DXGI 适配器；非 Windows 为空列表）。
pub(crate) struct AdapterChoice {
    index: u32,
    name: String,
    vram_bytes: u64,
    /// 是否有桌面输出（无 = 渲染节点/未激活虚拟显示驱动，标注提示不可用）。
    has_desktop_output: bool,
    /// 是否主显示器所属适配器（默认选择它最稳）。
    primary: bool,
    /// 是否疑似虚拟显示驱动（向日葵/ToDesk 等远控安装的 IDD 虚拟显示器——
    virtual_suspect: bool,
}

/// 更新/诊断/关于/日志区/沉浸切换/退出全部整合进本页）：
/// 所有新字段均有旧配置默认值，保存后视频管线热重建。
/// 设置项采集闭包：本节控件 → 配置值（含校验）。
///
/// 也顺带消除保存路径上的 RefCell 双重可变借用 panic（外层 borrow_mut 存活时再借）。
type SettingCollector = std::boxed::Box<dyn Fn(&mut Config) -> Result<(), String>>;

///
/// 任一节返回 Err → 调用方丢弃暂存副本，**真实配置不受影响**（保持「先全部校验、
/// RefCell 双重借用 panic 的关键——旧路径每点一次「保存并应用」就 panic 一次。
fn collect_into_staged(collectors: &[SettingCollector], staged: &mut Config) -> Result<(), String> {
    for collect in collectors {
        collect(staged)?;
    }
    Ok(())
}

/// 设置页：页头（标题 + 说明 + 保存）+ 错误行 + 四个子页签。
///
/// 界面重构 R203：旧版 4 组 13 区块单列堆叠成长滚动（「太长难找」）。
/// 现按任务拆四个子页签切换，各自独立滚动；采集闭包机制（collectors →
/// 先全部校验再落盘）不变。
fn build_settings_page(app: &AppRef) -> Box {
    let outer = Box::new(Orientation::Vertical, 16);
    outer.set_margin_start(24);
    outer.set_margin_end(24);
    outer.set_margin_top(20);
    outer.set_margin_bottom(20);

    let mut collectors: Vec<SettingCollector> = Vec::new();
    // 页头：标题 + 说明 + 「保存并应用」（页面态常驻，不再随弹窗销毁）。
    let (save, error_label) = sec_header(app, outer.clone());

    // ---- 四个子页：各带表单与滚动容器（页签切换互不牵动）----
    let form_general = Box::new(Orientation::Vertical, 16);
    let form_display = Box::new(Orientation::Vertical, 16);
    let form_watch = Box::new(Orientation::Vertical, 16);
    let form_security = Box::new(Orientation::Vertical, 16);
    let scroll_general = ScrolledWindow::new();
    scroll_general.set_child(Some(&form_general));
    let scroll_display = ScrolledWindow::new();
    scroll_display.set_child(Some(&form_display));
    let scroll_watch = ScrolledWindow::new();
    scroll_watch.set_child(Some(&form_watch));
    let scroll_security = ScrolledWindow::new();
    scroll_security.set_child(Some(&form_security));
    let (tab_bar, sub_stack) = build_settings_tabs(
        app,
        &[
            ("general", "set.tab.general", scroll_general.clone()),
            ("display", "set.tab.display", scroll_display.clone()),
            ("watch", "set.tab.watch", scroll_watch.clone()),
            ("security", "set.tab.security", scroll_security.clone()),
        ],
    );
    outer.append(&tab_bar);
    outer.append(&sub_stack);

    // ① 通用：运行模式 / 更新 / 共享入口提示 / 静态主机
    sec_role(
        app,
        form_general.clone(),
        scroll_general.clone(),
        &mut collectors,
    );
    sec_update(
        app,
        form_general.clone(),
        scroll_general.clone(),
        &mut collectors,
    );
    let host_pointer = sec_share(app);
    sec_static(app, form_general.clone());
    // ② 显示与采集：视频 / 显示模式 / 虚拟显示器 / 驱动状态
    sec_video(
        app,
        form_display.clone(),
        scroll_display.clone(),
        host_pointer.clone(),
        &mut collectors,
    );
    let (_dual_card, dual_box) = sec_display(app, scroll_display.clone(), &mut collectors);
    sec_vdd(
        app,
        scroll_display.clone(),
        dual_box.clone(),
        &mut collectors,
    );
    sec_driver(app, form_display.clone());
    // ③ 观看与输入：观看 / 按键映射 / 游戏模式
    let (watch_card, watch_box) = sec_watch(app, scroll_watch.clone(), &mut collectors);
    sec_keymap(app, watch_box.clone(), &mut collectors);
    sec_game(
        app,
        form_watch.clone(),
        watch_card.clone(),
        watch_box.clone(),
        &mut collectors,
    );
    // ④ 安全与网络：通用 / 端口 / 加密
    let (general_card, general_box) = sec_general(app, scroll_security.clone(), &mut collectors);
    sec_port(
        app,
        scroll_security.clone(),
        general_box.clone(),
        &mut collectors,
    );
    sec_cipher(
        app,
        form_security.clone(),
        scroll_security.clone(),
        general_card.clone(),
        general_box.clone(),
        &mut collectors,
    );
    sec_save(app, save.clone(), error_label.clone(), collectors);

    outer
}

///
/// GDK 号：1=左 2=中 3=右 **8=后退(侧键) 9=前进(侧键)**，4/5 是滚轮不算按钮。
/// 协议号：0=左 1=右 2=中 3=侧(Back) 4=侧(Forward)。
///
/// 且 HID 路径永远收不到 SIDE/EXTRA。现在不认识的按钮直接不映射。
// ================= 按规则 22 拆出的子模块（公开路径经 re-export 不变） =================
mod settings_header;
pub(crate) use self::settings_header::*;
mod settings_update;
pub(crate) use self::settings_update::*;
mod settings_share;
pub(crate) use self::settings_share::*;
mod settings_video;
pub(crate) use self::settings_video::*;
mod settings_role;
pub(crate) use self::settings_role::*;
mod settings_display;
pub(crate) use self::settings_display::*;
mod settings_vdd;
pub(crate) use self::settings_vdd::*;
mod settings_driver;
#[cfg(test)]
mod settings_driver_tests;
pub(crate) use self::settings_driver::*;
mod settings_watch;
pub(crate) use self::settings_watch::*;
mod settings_keymap;
pub(crate) use self::settings_keymap::*;
mod settings_game;
pub(crate) use self::settings_game::*;
mod settings_general;
pub(crate) use self::settings_general::*;
mod settings_port;
pub(crate) use self::settings_port::*;
mod settings_cipher;
pub(crate) use self::settings_cipher::*;
mod settings_static;
pub(crate) use self::settings_static::*;
mod settings_save;
pub(crate) use self::settings_save::*;
mod settings_tabs;
#[allow(unused_imports)] // 供 ui/tests_* 经 super::super::* 取用
pub(crate) use self::settings_tabs::*;
mod keys;
#[allow(unused_imports)] // 供 ui/tests_* 经 super::super::* 取用
pub(crate) use self::keys::*;
mod host_clients;
#[allow(unused_imports)] // 供 ui/tests_* 经 super::super::* 取用
pub(crate) use self::host_clients::*;
mod input;
#[allow(unused_imports)] // 供 ui/tests_* 经 super::super::* 取用
pub(crate) use self::input::*;
#[cfg(test)]
mod tests_a;
#[cfg(test)]
mod tests_b;
#[cfg(test)]
mod tests_c;
#[cfg(test)]
mod tests_diagnostics;
#[cfg(test)]
mod tests_settings;
