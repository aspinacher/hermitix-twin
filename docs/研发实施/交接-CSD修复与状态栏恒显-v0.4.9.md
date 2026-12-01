# 交接 — CSD 标题栏二段修复 + 底部状态栏恒可见（v0.4.9 批次）

## 1. 任务目标

- 修复用户实机反馈「右上角的关闭/最小化/最大化没了，也不能移动窗口」
  （v0.4.9 第一阶段 CSD 改动引入的回归）。
- 落实用户需求：「界面下方添加状态栏，含折叠/展开日志区域的小按钮；
  日志区域支持手动调整大小/高度，状态切换保持流畅」。

## 2. 完成范围

- `crates/hermitix-twin/src/ui.rs`（主体）、提交 `763d1fb`（已推送 gitee）。
- 不含发版动作：v0.4.9 版本级发版链（交接大文档、release.sh、四处记录同步）另行执行。

## 3. 关键改动与决策

### 3.1 CSD 根因（源码级实证，非猜测）

从 GitLab 拉取 gtk-4-24 分支源码逐行核对：

- `gtk/gtkwindow.c` `update_csd_visibility()`：
  `visible = !priv->fullscreen && priv->decorated; gtk_widget_set_child_visible (priv->title_box, visible);`
  → **`GtkWindow::set_decorated(false)` 会把 `set_titlebar` 注册的自定义 titlebar
  （HeaderBar）整体置为不可见**：标题行、三个自绘窗口按钮、拖动能力全部消失。
  这正是「按钮没了 + 窗口不能移动」两个症状的共同根因。
- `gtk_window_set_titlebar()` 内部调用 `gtk_window_enable_csd()`——
  仅设 titlebar 理论应压制原生边框，但 v0.4.7/v0.4.8 实证（截图 shot-047-1）
  原生 □—× 与 headerbar 并存，说明本平台运行时（gvsbuild GTK runtime）
  并未按该路径压制原生框。`gdk/win32/gdksurface-win32.c` 证实原生边框由
  `decorate_all`（GdkToplevel "decorated" 属性）驱动 WS_CAPTION 等样式位。

### 3.2 修复方案：分层开关（唯一同时满足四项目要求的写法）

| 需求 | 手段 |
|---|---|
| 原生边框/系统 □—× 消失 | GdkToplevel 层 `set_decorated(false)`（Win32 清样式位） |
| 自绘按钮 + 标题行可见 | GtkWindow 层恒 `decorated=TRUE`（update_csd_visibility 放行） |
| 窗口可拖动 | headerbar 上补 `GestureDrag` → `begin_move`（阈值 6px 后 claim） |
| 沉浸态无回归 | ImmersiveMode 切换不再触碰 `set_decorated` |

具体：

1. 删除 `win.set_decorated(false)`（原 603 行）。
2. 新增纯函数式 helper `suppress_native_frame(win)`：`win.surface()` →
   downcast `gdk::Toplevel` → `set_decorated(false)`；挂两处——
   `win.connect_realize`（映射前更新样式位，无闪烁）+ present 后兜底。
3. headerbar 补拖动移窗手势（`GestureDrag` + `EventSequenceState::Claimed`
   + `toplevel.begin_move`，先 `unfullscreen`）——与 `GtkWindowHandle`
   同机制：超阈值才 claim，按钮 click 手势先到先得互不抢占
   （点按钮=点击，拖空白=移窗）。
4. 沉浸模式：删三处 `set_decorated`（Fullscreen/Borderless/Windowed），
   Borderless 回归 `maximize` + chrome 隐藏语义。
5. 状态栏恒可见：`status_bar.set_visible(true)`；`set_log_area_visible`
   只切状态栏内部日志面板（`log_panel` 可见性 + vexpand + sash snap）。
   `chrome_status_was_visible` 字段连同初始化/引用全部删除（不兼容旧代码纪律）。
6. 折叠按钮去 `flat` 类（常驻态需控件边界）；日志文案改为
   「已收起（点状态栏显示日志可再展开）」。

### 3.3 与 v0.4.9 第一阶段改动的衔接

第一阶段（配色 background-image:none、原生控件收编、发现列表自过滤、
CSD 按钮自绘、本地图标主题注册、打包补 share/icons）保持不动；
本提交只回退 `set_decorated(false)` 这一处错误决策并补齐拖动。

## 4. 验证方式及结果

- `cargo test --workspace`：全绿（219 项通过、1 项既有 ignored、0 失败）。
- `cargo clippy --workspace --all-targets`：0 warning / 0 error。
- `cargo build -p hermitix-twin --release`：成功。
- 未做截图/ GUI 复现（用户明确规则：已指明的问题直接修，不做复现验证）；
  视觉效果交由用户实机确认（见 §7）。

## 5. 已知限制或风险

- **GdkToplevel 层 decorated=false + GtkWindow 层 decorated=true**
  是非主流组合（GTK 文档以 GtkWindow 层为入口）；本平台实证必须如此，
  但 GTK 小版本升级后需回归一次标题栏三态（有框/无框/沉浸）。
- `begin_move` 用 `last_event.time()` 取时间戳，极端路径取 0
  （GDK_CURRENT_TIME）；win32 后端 grab 以 GDK_CURRENT_TIME 可工作，
  但属兜底路径，待实机拖动验证。
- 拖动阈值硬编码 6px²（对齐 GTK 默认行为），未做成常量。
- 状态栏恒显后 Paned 末端窗格在折叠态只剩状态行（约 24px）：
  源码推理 GTK Paned 会按末端自然高度钳位、不留空白带，待实机确认。

## 6. 未完成事项

- v0.4.9 版本级发版链：交接大文档、scripts/release.sh、四处记录同步。
- 自动更新完整 e2e 验证（用户此前明确要求的独立任务）仍待执行。
- 真人实机走查：标题栏按钮/拖动、系统菜单（右键标题栏）——本次未验。

## 7. 后续接手所需上下文

- GTK4 CSD 关键源码位置：`gtkwindow.c update_csd_visibility()`（titlebar
  可见性门）、`gdksurface-win32.c gdk_win32_toplevel_set_property`
  （decorate_all → 样式位）、`gtkwindowhandle.c drag_gesture_update_cb`
  （begin_move 同款参考实现）。
- 本平台 GTK runtime 行为与 GTK 文档的差异点（set_titlebar 不压制原生框）
  已记录在 ui.rs `suppress_native_frame` 文档注释，改动前必读。
- 状态栏/日志面板相关：`log_pane`(Paned) start_child=内容区/end_child=状态栏；
  高度持久化链 = position-notify → on_log_sash_dragged → 800ms 防抖落盘；
  展开恢复 = snap_log_sash_to_log_height。