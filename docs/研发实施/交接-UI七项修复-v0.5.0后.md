# 交接 — UI 七项实机反馈修复（v0.5.0 制品后批次 → 已随 v0.5.1 发版上线）

> 版本定位：源码已合入 main 并**已发版**——v0.5.1（Gitee Release id 1393929/tag v0.5.1，当前唯一在线 Release；zip 18,703,073B sha `64fee44f…b6ad` + MSI 14,713,484B sha `e0a5cb17…5691`、ProductCode {6153C85C-6081-46EB-B4B0-919E4E3B858A}，双附件匿名复核一致；manifest latest=0.5.1）。v0.5.0 Release（id 1393360）按「只留最新版」策略已删（tag 保留）。
> 修复对象 = v0.5.0 制品实机反馈的 7 项 UI 问题，逐条「明确问题直修」落地。

## 1. 任务目标

修复用户对 v0.5.0 制品（dist/hermitix-twin-0.5.0-win64）实机反馈的 7 项界面问题：

| # | 问题（用户原话） | 目标 |
|---|---|---|
| 1 | 配对码的自动刷新间隔调整为 1 分钟 | 轮换周期 30s → 60s，文案同步 |
| 2 | 日志栏无法正常收起 | 收起后底部不留空白带 |
| 3 | 界面的颜色一块一块的需要处理下 | 主题色板覆盖 GTK 默认残留控件 |
| 4 | 左上角多余的标题还是没有处理 | 顶栏去掉「Hermitix Twin」应用名标签 |
| 5 | 左侧的导航栏设计的太别扭了，菜单重新取名，最好都是四字中文 | 导航三项改四字中文 |
| 6 | 远程协助本机默认打开 | 冷启动默认进入主机模式 |
| 7 | 最大化最小化关闭的按钮多了一份 | CSD 架构迁正，右上角只剩一套按钮 |

## 2. 完成范围

七项全部完成并通过编译/测试/clippy（详见 §4）。改动集中在两个文件：

- `crates/hermitix-twin/src/ui.rs`（任务 1/4/5/6/7 主体 + 任务 2 逻辑）
- `crates/hermitix-twin/src/theme.rs`（任务 3 色板扩面 + 结构守卫单测）

无协议/网络/存储行为变更；未新增配置字段（沿用「产品行为直修」口径，与 PIN 周期常量同模式）。

## 3. 关键改动与决策

### 3.1 配对码周期 30s → 60s（任务 1）
- `ui.rs` `PIN_REFRESH_SECS: u64 = 30 → 60`，注释随版本记录；两处 format! 文案（开关区提示、设置页说明）自动跟随，无第二份字面量。
- ticker 链路（`host_mode` 开启后每 1s 比对 Instant）不动，锚点重置逻辑不变。

### 3.2 日志收起留白（任务 2）
- **根因**：GtkPaned 不因子件隐藏而收缩窗格——`set_visible(false)` 后 sash 位置原样保留，底部留空白带。
- **修复**：收起分支显式把 sash 压到 `max_position()`（`snap_log_sash_to_collapsed`，`log_sash_guard` 防止程序置位被 position-notify 当成用户拖拽持久化）；末端新最小高度需等隐藏生效后的下一轮 layout 才刷新，故迟一拍 50ms 重试收敛（幂等，最多 20 次）。
- `set_log_area_visible` / `toggle_log_area` 接收器由 `&self` 改 `self: &AppRef`（迟拍闭包需 Rc 克隆）。

### 3.3 界面配色斑秃收编（任务 3）
- **根因**：v0.4.8 起全部色值移交 theme provider，但 v0.4.9 只收编了「带背景图层的原生控件」（按钮/开关/滑杆/滚动条），**未覆盖**：普通 ListBox 行 hover/selected（设备页/互信页/设置页表单行——GTK Default 选中态是系统蓝块）、`frame > border`（日志面板/视频画布外框描边环）、`paned > separator`（sash）、`combobox button`（内部按钮含默认 box-shadow）。
- **修复**（`theme.rs build_css` 扩面，选择器特异地收窄避免误伤 nav-sidebar 自有规则）：

  ```css
  list > row            { background-color: transparent; background-image: none; }
  list > row:hover      { background-color: surface_3; }
  list > row:selected   { background-color: brand_50; color: text_1; }
  frame > border        { border-color: border; }
  paned > separator     { background-color: border; background-image: none; }
  combobox button       { background-color: surface_2; border-color: border; box-shadow: none; }
  combobox button:hover { background-color: brand_50; border-color: brand_200; }
  ```
- **决策记录**：不写 `list > row label { color }`  blanket 规则——会以更高特异性压掉行内 `.muted`/`.online-text` 语义色（muted 是 opacity 降权，靠继承即可）；导航行 hover/selected 由 `list.nav-sidebar > row:*`（特异性 0,2,2 > 0,1,2）继续接管，行为不变。
- 守卫测试 `css_contains_all_surface_and_semantic_rules` 扩键（paned > separator / list > row:selected / frame > border / combobox button）。

### 3.4 左上角多余标题（任务 4）
- 删除 `build()` 中 `app_title` Label 及其 append；静态 CSS 死类 `.app-title` 整行移除（不兼容旧代码纪律）。侧边栏品牌头保持唯一名称展示位。

### 3.5 导航四字中文（任务 5）
- `nav_row` 三项：「远程协助」保留、「设备」→「设备管理」、「设置」→「系统设置」；设备页/设置页页头大标题同步改写（用户视角只认一处命名）。

### 3.6 远程协助本机默认打开（任务 6）
- 在 `win.present()` + `suppress_native_frame` 之后挂 idle 回调：`ra_host_switch.set_active(true)` → 走既有 notify 链路 → `toggle_host_mode(true)` → `start_host()`（广告 + runtime + 配对码生成 + 识别码卡展示 + 状态行）。
- **决策记录**：不新增配置项（如 `host_auto_start`）——用户要求的是默认行为而非可选项；每次冷启动均默认共享，用户可随时「停止共享」关闭。启动期 `tx` 已就绪（`*app.tx.borrow_mut()` 在 present 前完成），idle 保证窗口已映射，时序安全。
- **取舍**：mDNS 广播与监听端口每次启动即占用；若端口被占（同机旧实例）走既有失败路径（状态行「启动失败：…」、开关回弹），不阻断启动。

### 3.7 窗口按钮「多了一份」（任务 7，CSD 架构迁正）
- **根因**：v0.4.9 的两层开关设计在实机未生效——GtkWindow 层恒 decorated=TRUE 保 titlebar 渲染，GdkToplevel 层单独 `set_decorated(false)` 没能清掉 Win32 caption（v0.5.0 制品上原生 □—× 与自绘 win-ctrl 并存）。
- **修复**（回到 v0.4.9 第一阶段实证有效的路径）：
  1. 移除 `win.set_titlebar(Some(&header))`——`GtkWindow::set_decorated(false)` 会把 title_box 整体置不可见（gtkwindow.c `update_csd_visibility`：`visible = !fullscreen && decorated`），自绘 header 若注册为 titlebar 会整体消失（v0.4.9 第一阶段「按钮没了、窗口不能移动」教训）；
  2. header 改为窗口内容区顶部第一子件（新 vertical shell：`[header][log_pane]`），`set_title_widget`/pack_end/沉浸态 `set_visible` 全部照旧生效；
  3. `win.set_decorated(false)`（GtkWindow 层，实证可清 Win32 样式位）+ GdkToplevel 层 `suppress_native_frame` 保留为双保险（realize + present 后兜底）。
- 拖动移窗：header 上的 GestureDrag（≥6px 阈值 claim + begin_move）不依赖 titlebar 注册，内容区子件同样工作；点按钮仍是点击（click 手势先到先得）。
- 沉浸模式不再触碰 decorated：Fullscreen/Borderless 只走 fullscreen/maximize + chrome 隐藏（`set_immersive` 注释已同步改写）。

## 4. 验证方式及结果

| 验证项 | 结果 |
|---|---|
| `cargo test --workspace` | **222/222 通过**（0 失败；较 v0.5.0 基线 222 持平——新增的是 theme 内单测扩键与结构守卫，未新增计数在别的 crate） |
| `cargo clippy --workspace --all-targets` | 零警告 |
| `cargo build --release -p hermitix-twin` | 通过（16.66s） |
| 新增守卫单测 `all_palettes_css_is_structurally_sound` | 通过：8 套色板 × 括号配平/无残留占位符/无空规则块/声明全部闭合 |
| `css_contains_all_surface_and_semantic_rules` 扩键 | 通过：新选择器全部在物化 CSS 中 |
| GUI 冒烟（release 二进制试运行） | **本会话无显示环境**（Bash 工具运行在无桌面的 RDP 会话，GUI 二进制 0.17s 静默退出；用户实机 RDP-Tcp#15 已有 v0.5.0 实例运行，单实例防护按设计拦住第二次启动，未强杀用户进程）。CSS 合法性由结构守卫单测兜底；真实观感待用户实机复验（见 §6） |

## 5. 已知限制或风险

1. **无边框边缘缩放**：`set_decorated(false)` 去掉 caption 后，窗口尺寸调整依赖最大化按钮与默认尺寸；边缘拖拽缩放取决于 GDK win32 对 WS_THICKFRAME 的处理（v0.4.9 设计意图同样是「无原生边框」，非本次新增回归；若实机确认边缘无法缩放，后续可在内容区补 resize 热区或改走保留 THICKFRAME 的分层方案）。
2. **默认开主机的端口占用**：每次启动即广播 + 监听 48010；同机若已有实例占用端口，走「启动失败」状态行路径（已有逻辑），不影响应用可用性。
3. 本会话未能跑 GUI 冒烟（无显示环境），7 项修复的**真人观感**均未验证——代码级验证齐全，实机走查项已登记（D72–D78）。
4. 自动开主机后，用户若从不需要共享，每次启动都会广播本机存在（mDNS `_hermitix-host._tcp.local`）——这是「默认打开」的预期语义，非缺陷；若用户期望「记住上次选择」，需新增配置项，列为未完成事项。

## 6. 未完成事项

1. **D72–D78 真人走查**（制品 `dist/hermitix-twin-v0.5.1-win64-portable.zip` 已上线，解压即用）：重点是 D75（亮/暗双主题列表行/外框/sash/combobox 观感）与 D78（右上角只剩一套按钮 + 拖动移窗 + 最大化图标切换）。本批发版会话无桌面显示环境，GUI 冒烟未跑（release 构建 + 全量测试门禁已过，非制品问题）。
2. 自动更新全链路 e2e（本地假 manifest 服务器跑 检测→下载→应用→重启→版本确认）仍待执行（v0.5.0 遗留）。
3. ~~下一发版决策~~：已于 2026-12-02 按「发版零确认」新规直接发版 v0.5.1（见文首定位）。
4. 若用户反馈「不要每次启动都开共享」：再评估 `host_auto_start` 配置项（当前固执念：无配置）。

## 7. 后续接手所需上下文

- **关键文件坐标**（ui.rs）：`PIN_REFRESH_SECS` @70；`suppress_native_frame` @485（文档含 CSD 架构变迁史）；shell 组装 + `set_decorated(false)` @993-1003（build 尾段，set_child(shell) 之后）；启动默认开主机 idle 回调 @1196-1204（present + suppress 之后）；`snap_log_sash_to_collapsed` @1624；`toggle_host_mode` @1697；`start_host` @1743；`set_immersive` 注释 @1305。
- **theme.rs**：`build_css` @356（v0.5.0 扩面注释在文档头）；守卫测试 `css_contains_all_surface_and_semantic_rules` 与 `all_palettes_css_is_structurally_sound` 同在 tests mod；8 套色板常量表不变。
- **验收登记**：`docs/研发实施/UI验收清单.md` D72–D78（含复测步骤与预期）；D66 预期已按新架构改写。
- **环境事实**：Bash 工具会话无桌面（GUI 冒烟不可用）；用户实机会话 RDP-Tcp#15 运行 dist/hermitix-twin-0.5.0-win64 实例（PID 67432），测试启动会被单实例防护拦下（HT_ALLOW_MULTI=1 旁路，但无桌面仍起不来）。
- **版本基线**：工作树版本号 = 0.5.1（tag v0.5.1，提交 36d1596 bump / 62d15dd 发布记录）；线上唯一 Release = v0.5.1（id 1393929，双附件匿名复核一致）。发版链执行记录：release.sh 本地全流程通过，远端 Release 创建首遇 Gitee curl 连接重置、续跑创建成功（1393929）；MSI 由 build_msi.sh 补建并作第二附件上传，回读 ProductCode {6153C85C-6081-46EB-B4B0-919E4E3B858A}；v0.5.0 Release（1393360）按既定策略删除。