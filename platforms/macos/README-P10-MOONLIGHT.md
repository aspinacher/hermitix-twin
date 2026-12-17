# Hermitix Twin — macOS 壳补充记录（P10 修订记录）

> 由来（2026-12-17）：README.md 超出「一般文档 ≤15,360B」尺寸红线，按验收任务拆分。
> 本文件 = 甲部：P10 Moonlight 风格化修订记录（原 README §0.5；设计规范唯一事实源 = docs/design/UI-moonlight-style.md）。
> 乙部（P8 时代存档：原 README §0/§4/§5）已于 v3 双板任务整体迁至 [README-P8-ARCHIVE.md](README-P8-ARCHIVE.md)（内容原样、原节号保留）。
> README.md 保留用户首编必需内容。代码仍为盲写未验证：首编风险见 README.md 首编检查清单第 11-20 条。
## P10 一期 Moonlight 风格化修订记录（原 README §0.5 · 2026-12-17）


设计规范 = docs/design/UI-moonlight-style.md（唯一事实源）。本轮**只改 platforms/macos/Sources/HermitixShell
UI 层**：协议/绑定零改动（bindings/、crates/ 只读；hermitix.swift 生成物不动）；FFI 调用点与线程纪律
与 P8 完全一致。§4 macOS 映射 = NSApp dark / 磁贴网格=自定义 NSView+layer / 流化=全屏+overlay
（NSTrackingArea 鼠标显隐）/ 配对=居中卡片（child window）/ PIN 等宽数字。新增文件：Theme /
StatusPill / HostTileView / StreamingOverlay / CardWindows / PairingCard / SettingsPanel；
ShellController 重构为页面编排（浏览 ↔ 流化）；main.swift 加 NSApp dark appearance；VideoRenderer
加壳侧统计计数。ErrorText / InputBridge / AudioOutput / AudioRing / MediaSinkBridge 零改动。

### A.1 规范 §1-§4 → 实现位置对照

| 规范节 | 要求 | 实现位置 |
|---|---|---|
| §1 色板 | 深色 10 色 sRGB | Theme.swift（全部 UI 颜色唯一源） |
| §1/§4 深色外观 | NSApp dark | main.swift（NSAppearance(named:.darkAqua)，10.14+） |
| §2 字体 | 卡片标题 15-16 medium / 正文 13 / 辅助 11-12 / PIN 24-28 等宽加字距 | Theme.swift 字体函数；PIN = monospacedSystemFont 26 + kern 6 |
| §3.1 浏览页 | 磁贴网格圆角 14 / 间距 14 / 列自适应 2-6；HostTile surface+状态点+hover/选中 elevated+2px accent 描边 | HostTileView.swift（HostTileView+HostGridView；单击选中 / 双击配对） |
| §3.2 流化页 | 全屏优先；overlay 鼠标显/3s 自隐；顶=主机名+统计、底=断开 danger+gear；bg 88% 渐变底纹；断开即确认无弹窗 | StreamingOverlay.swift + ShellController（VideoFocusView/overlay 各自 NSTrackingArea → touch()；页面切换 showBrowse/showStreaming） |
| §3.2 统计 | fps/字节率/epoch 小字半透 | FFI 无统计方法 → 壳侧自测：VideoRenderer.sampleStats()（已显示帧/字节计数，1s 采样；D2） |
| §3.3 配对 | 居中卡片 surface/radius 16/宽 ≤360；主机名+6 位等宽输入+确认/取消；错误=卡内 danger 小字、不用系统弹窗 | PairingCard.swift + CardWindows.swift（borderless child window canBecomeKey，主窗居中） |
| §3.4 设置 | 壳无常驻导航；入口=overlay gear→模态面板；分组卡片一行一项 | SettingsPanel.swift（会话信息只读 / 音频+全屏开关 / 3s 自动刷新双向同步） |
| §3.5 状态 | 底部居中 StatusPill 深色 3-4s 自隐；错误可驻留；不用系统弹窗 | StatusPill.swift（替换 v1 状态文本行；setStatus 话术入口不变） |

### A.2 决策记录（取舍按规范原则自决）

- **D1 ESC 不绑退出**：§3.2 提示 exit=ESC，但 esc 在主机键表内（InputBridge 已回传）——绑 ESC
  断开会砍掉远程 ESC 输入，违反「输入采集零删减」硬约束 → 退出流化 = overlay 断开按钮
  （§3.2 后半句「即确认、不再二次弹窗」保留）。
- **D2 统计壳侧自测**：Session 协议无 fps/字节率方法（一期协议零改动）→ VideoRenderer 在渲染
  队列计数已显示帧/字节，控制器 1s 采样算 fps/字节率；口径 = 壳显示侧（30fps 上限丢弃不计），
  非主机上报。
- **D3 PIN 单输入框**：§3.3「自动前移」暗示 6 格；盲写纪律下焦点管理失败模式更少优先 → 单框
  + ASCII 数字过滤（最多 6 位）+ Enter 提交；校验语义与 ad5bf0d 完全一致（count==6 且全 ASCII
  数字），错误提示移入卡内（danger 小字，§3.3）。
- **D4 系统 accent 偏差**：NSSwitch / NSButton 默认按钮开态跟随**系统 accent 色**（macOS 14 前
  无强制 app accent 的稳定公开 API）→ 可能与 §1 accent #8B7CF6（v2 紫）有偏差；记为已知偏差，
  严格对齐需二期改自定义控件。
- **D5 设置入口**：§3.4 壳设置仅流化中可达（overlay gear）；「3s 自动刷新」同时保留在浏览页
  头部（既有入口零删减，两处双向同步同一状态）。
- **D6 会话态门**：流化中轮询/刷新不覆盖状态提示（Android b6ae003 同法修，macOS 壳本轮跟上）
  ——设备磁贴照更新，StatusPill 留给会话事件。
- **D7 全屏形态**：窗口加 .resizable，视频区随窗口自适应铺满（全屏优先的窗口级形态）；系统级
  全屏 = 设置面板开关（window.toggleFullScreen；NSWindowDelegate 全屏回调同步开关回显）。
- **D8 start_media 失败仍切流化页**：会话保留、overlay 断开可达（断开入口零删减）；错误经
  StatusPill 驻留提示。
- **D9 文案指针更新**：仅 UI 指向性文案更新（「点击列表行」→「点击磁贴」等）；**FFI 错误话术
  零改动**（ErrorText.swift 未动），连接/断开/会话态话术原文保留。
- **D10 StatusPill 驻留口径**：「错误可驻留到下次操作」= 驻留到下一次 setStatus（含触发状态的
  用户操作）；不另加全局点击监听。

### A.3 功能零回归对照

list_hosts(1500ms) ✓ / 手动刷新+「扫描中…」态 ✓ / 3s 自动开关 ✓ / PIN 6 位 ASCII 校验 ✓ /
连接（后台握手 + MINOR#2 关窗竞态清理）✓ / 断开（即确认）✓ / start_media(audio:true) ✓ /
stop_media（幂等）✓ / 输入采集（InputBridge 零改动）✓ / 音频（AudioOutput 零改动；**新增**设置
面板 setAudioEnabled 热开关接线——FFI 既有 :736，非新协议）✓ / onSessionLost 不自动重连 ✓ /
输入发送失败 2s 限速 + Protocol v2 门话术 ✓ / 13 错误变体话术 ✓ / 关窗清理时序 ✓。

### A.4 v2 修正波增量（2026-12-17 · 规范 v2 §1/§3.2/§4 驱动）

- **accent 紫化**：Theme.swift `accent` #4C8DFF→#8B7CF6、`accentDim` #2F5FCC→#6E5FD0（全壳唯一
  色值定义点，grep 0x 字面量复核无遗漏；HostTileView 选中/hover 描边与已连接状态点自动跟随；
  确认钮/NSSwitch 仍系统 accent——D4 偏差描述已同步更新）。
- **统计行默认关+开关**：StreamingOverlay 统计行（fps/字节率/epoch）默认隐藏；设置面板「观看」
  组新增「显示统计」开关（NSSwitch），状态经 UserDefaults 持久化（键 `showOverlayStats`，缺省
  false=隐藏）。注：既有「3s 自动刷新」为内存态不持久（全壳 grep 无 UserDefaults 使用）——本开关
  为壳内首个持久化项；采样 timer 与开关解耦（隐藏仅停渲染，切换无需重启 timer）。
- 面板高度 470→510（观看组 +34 行后底距复算：通用卡底 67 > 关闭钮顶 46，余 21）。
- 门：盲写纪律不变（不编译，交用户首编）；自查=括号配平+字节级行数+git 范围=platforms/macos。

### A.5 二期②e AppTile 应用网格（2026-12-17）

- **流程**：握手后不再自动起桌面流——start_media(audio:false)→网格页（桌面磁贴恒首位）→后台
  listApps→点磁贴 start_app→成功才流化。**顺序偏差（lead 裁决）**：契约「start_app 先于
  start_media」不可行——②b/②c 管线未启动门（lib.rs:335/421、test:172）→相反；
  网格期主机采桌面（带宽代价 v1 接受）。三端统一。
- **新增 AppGridView.swift**（252 行）：AppTileView（首字母占位砖 accent-dim+名下方；radius 14；
  色值零硬编码）+AppGridView（列 2-6/间距 14）+AppGridPage（断开幽灵钮=D8 延伸；resize 自重排）。
  封面/运行点=backlog。
- **点击**：start_app 失败=驻留话术（0x+message 直出）+留网格页；listApps 失败=降级串流+驻留
  pill「应用目录不可用，已直接串流桌面」。
- **音频（lead 批准）**：网格期静音；进流化 setAudioEnabled(true) 开门控。**守卫**：会话代门丢弃
  迟到结果；输入仅流化期启用。
- 门：verify_2e_macos.mjs EXIT=0。
### A.6 v3 双板 + 主题切换（2026-12-17 · spec v3 §1.1/§1.2/§3.4 · 用户裁决）

- **裁决**：整个界面都是黑色的看着太难受了 → **默认=浅色**（柔和暖白低眩光）；暗板 = v2 §1 表值原样保留；
  设置主题行 = 三态分段（浅色/深色/跟随系统；NSSegmentedControl 系统原生即 §3.4 胶囊形态）。
- **Theme.swift 双板化**：ThemeChoice{light=0 默认/dark/auto} + UserDefaults 键 `themeChoice`（循 showOverlayStats
  先例；键缺失 = integer 0 = 浅色）。Palette.light = §1.1 基准值 / Palette.dark = v2 值 + 新角色推导值
  （bgSubtle/border/accentText/selectedTint——暗板无 v2 对应）。Theme.* 全为计算属性 → 消费点零改动自动
  跟随；grep 复核 Theme.swift 之外零 6 位 hex 字面量（videoFocusView 黑底 = 视频 letterbox 语义保留，非主题色）。
- **切换链路**：Theme.apply = 持久化 + palette 重解析 + NSApp.appearance 三态（aqua/darkAqua/nil=跟随系统；
  NSAppearance(named:) optional 跳过循原 main.swift）+ onChange → ShellController.applyTheme 重着色物化 UI
  （窗口/页头/占位/两类网格/overlay/pill）；设置面板自身经主题回调整体重建（避免控件回调内自关窗）；
  跟随系统期运行时系统外观变化经 ThemeAppearanceProxy.viewDidChangeEffectiveAppearance 兜底。
- **设置面板**：通用组 +主题行（+34）→ 面板高 510→544（通用卡底 67 > 关闭钮顶 46，余 21）。
- **新文件**：FFIError.swift（asFFIError + codeForDisplay 自 ShellController.swift 拆出——800 行上限，语义零
  改动，private→internal 同模块）；ShellController 7 个 UI 属性放开 private（Theme.swift applyTheme 扩展用）。
- **零回归**：②e 网格/统计开关/accent 紫化/FFI 调用点与线程纪律不变。门 = verify_p10_theme_macos.mjs。

### A.7 v2.1 设备列表视图切换（2026-12-17 · 规范 §3.1「视图切换」· 用户要求）

- **入口**：浏览页头右侧两态分段（与刷新控件同行、置其左侧；NSSegmentedControl 图标
  square.grid.2x2/list.bullet——循主题行先例 4c59f18；SF Symbols nil → 空图兜底，README 第 20 条）。
  默认=平铺（现状 HostGridView 零改动）。
- **列表模式**：新 HostListView.swift（301 行）——HostRowView 自绘行（状态点+名称+地址小字+右侧
  chevron 连接入口；行高 44；hover/选中=elevated 底+选中 2px accent 描边同磁贴语义；底部 Theme.border
  发丝分隔线）。非 NSCollectionView（盲写纪律：循 HostTileView 自绘风格）。单击选中/双击配对/页头
  「连接」钮语义与网格完全一致（连接入口=chevron 示能+双击+页头钮三通道）。
- **持久化**：UserDefaults 键 `deviceListTile`（循 themeChoice/showOverlayStats 先例；缺省=integer 0=
  平铺）；启动读持久值（buildUI 尾 applyDeviceViewMode）+切换即时重渲染（文档视图切换+全量重建）。
- **拆分纪律**：ShellController 791→797 行（接线足迹=2 属性+分段构建 7 行+4 处调用点替换；余量 3 行）；
  视图模式逻辑全部在 HostListView.swift 扩展（循 FFIError.swift 拆分先例）；devices/selectedDeviceID/
  tileTapped/tileDoubleTapped/setStatus 放开 private→internal（循 4c59f18 七属性先例）。Theme.applyTheme
  增 deviceListView?.applyTheme() 重着色（Theme.swift 200 行）。
- **零回归**：网格/刷新/轮询/配对/连接生命周期不变；applyDeviceViewMode 的 connectedID 给 nil（浏览页
  session 恒 nil——showBrowse 仅在 teardownSession 置 nil 后；极端时序由 3s 轮询补连接态）。
  门 = verify_p10_viewtoggle_macos.mjs（括号配平 lexer+字节级行数 ≤800+README ≤15360B+范围=
  platforms/macos+色值哨兵）。
### A.8 v3.1 首页背景图片+三端校准 wave（macOS 端）（2026-12-17 · spec §3.6 · 用户要求）

- **背景图片（新 HomeBackground.swift 252 行；twin d73f592 / android 4a00fbb 同语义）**：
  设置「通用」组背景图片行（状态+选择图片…/清除；自足反馈 android 同口径——不占 StatusPill）；
  NSOpenPanel runModal（borderless 子窗 sheet 不可靠——清单 22；过滤 png/jpg/jpeg/bmp/webp 同
  twin）；复制入 ~/Library/Application Support/HermitixTwin/home-background.*（与 identityDir
  同目录；文件存在=单一事实源，清除=删文件；同干多文件按名排序取首条）。渲染=browseContainer
  最底层 cover 自绘（等比填满居中裁切；setFrameSize 重绘）+ Theme.homeScrim（浅白 45%/深黑
  45% 随板——twin rgba 0.45 / android #73FFFFFF/#73000000 同值）；卡片/控件 palette 不变；
  无图=层隐藏零回归。面板高 544→578（通用组 +34 行，通用卡底 67 > 关闭钮顶 46 余 21——A.6 同式）。
- **校准 wave**：浅板 danger 0xD9433B→0xCC3E37（白底 4.87/#F7F6F3 底 4.51 ≥4.5——twin c7b282e/
  android 835e721 三端同值；暗板不动；复跑 = .localdata/calib-contrast/verify.mjs）+ 新角色
  borderStrong（亮 0xD5D2CA/暗 0x3D3D3D twin 同值）/isDark/homeScrim；StatusPill 1px
  borderStrong 描边（twin 64fcbe2 同构；android 用 ghost_stroke——端差异在案）。
- **接线足迹**：ShellController 799→800（+1 = buildUI installLayer 一行，余量 0；其余逻辑全在
  HomeBackground.swift——FFIError.swift 先例）；Theme.applyTheme + HomeBackground.applyTheme()
  （Theme.swift 222 行）。
- **首编清单增量（README.md 已顶红线 15286B/15360B——记此）**：
  22. 背景图片：UTType 标识符（.png/.jpeg/.bmp/.webP，11+）报错→删 allowedContentTypes 行
      （对话框全文件、install 验扩展名）；NSImage(contentsOfFile:) 无降采样（android 有
      inSampleSize——v1 从简，大图可能慢）；cover = max 缩放居中裁切自绘。
  23. 校准：danger 0xCC3E37 三端同值；StatusPill border = Theme.borderStrong（borderWidth 1 +
      cornerRadius h/2 同层——描边不可见查 cornerRadius 与图层叠放）。
- 门 = verify_p10_bg_calib_macos.mjs（括号配平 lexer+字节级行数 ≤800+README ≤15360B+范围=
  platforms/macos+色值哨兵（0xD9433B 零残留/Theme 外零 hex）+要素在位）。


