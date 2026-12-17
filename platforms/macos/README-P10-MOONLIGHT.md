# Hermitix Twin — macOS 壳补充记录（P10 修订记录 + P8 时代存档）

> 由来（2026-12-17）：README.md 超出「一般文档 ≤15,360B」尺寸红线，按验收任务拆分。
> 本文件 = 甲部：P10 一期 Moonlight 风格化修订记录（原 README §0.5；设计规范唯一事实源 = docs/design/UI-moonlight-style.md）
> + 乙部：P8 时代存档（原 README §0 / §4 / §5，内容原样、原节号保留）。
> README.md 保留用户首编必需内容。代码仍为盲写未验证：首编风险见 README.md 首编检查清单第 11-17 条。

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

---

## P8 时代存档（内容原样、原节号保留；拆分由来见文件头）

## 0. 二审修订记录（2026-12-17）

独立二审（macos-shell-reviewer：对照生成物逐行 + SDK 细节外部权威源核验）发现并已修复：

- **B1/B2** AudioOutput render 闭包：bufferList 导入为非可选（去条件绑定）；AudioBuffer 字段名 `.data` → `.mData`；
- **B3** Package.swift：裸 `-rpath` 被 swiftc 拒 → `-Xlinker -rpath -Xlinker`；
- **B4** modulemap `use "_Builtin_std*"` 在 Xcode 26/27 击穿 canImport（uniffi #2917、0.33 未修）→ 脚本复制时剥离该两行（**需真机首编验证**——盲审唯一不能闭环项；若首编仍报 `cannot find type 'RustBuffer'` 级联 → 走备选 B：删复制行、让 SwiftPM 自动合成 modulemap）；
- **M1** InputBridge：空格键永不发送 → `chars == " "` 映射 `"space"`（主机接受集成员 lib.rs:427）；
- **MINOR** #1 activate 弃用分支、#2 关窗竞态 stopMedia 清理、#3 PIN 仅收 ASCII 数字。

其余文件零发现或仅 MINOR（ShellController 全部 FFI 签名与生成物相符；ErrorText/AudioRing/MediaSinkBridge/VideoRenderer 零发现）；线程纪律与生命周期审查通过。修复后预期首编通过概率高——仍报错请照清单原样发回。

## 4. 架构：线程模型与背压（设计 §2.1）

所有 MediaSink 回调在 **Rust 管线线程同步触发，壳不得阻塞**（阻塞会拖停分发线程，
核心侧 12s 看门狗兜底）。壳侧线程归属：

```
Rust 分发线程 ──onVideoFrame──▶ VideoRenderer.submit（深拷贝→最新帧槽，丢旧留新）
                                  │ 至多调度一次
                                  ▼
                         串行渲染队列 renderPass（BGRA→RGBA 交换 + CGImage）
                                  │ DispatchQueue.main.async
                                  ▼
                         主线程 imageView.image（≤30fps 硬上限）

Rust 音频线程 ──onAudioFrame──▶ AudioRing.push（NSLock 短临界区，满丢最旧）
CoreAudio 渲染线程 ◀──ring.pop── AudioOutput 的 AVAudioSourceNode render block
                                  （i16 LE→Float32；欠载补零静音）

主线程（AppKit 事件循环）──NSEvent 本地监控──▶ InputBridge → session.sendInput（同步 UDP）
Rust 管线线程 ──onInputNack/onVideoError/onSessionLost──▶ main.async → 状态行（非模态）
```

- **视频节流**：双保险——槽位丢旧留新 + ≤30fps 硬上限（帧间隔 <33ms 直接丢）。
- **音频**：1920B/帧（48kHz 立体声 i16 LE 10ms）入 2s 环形缓冲；欠载补零与核心
  「全零静音帧」语义一致；音量壳侧自管（系统输出音量），v1 不上 FFI。
- **输入**：NSEvent.addLocalMonitorForEvents 只采集**本窗口聚焦**时的事件，回调在
  主线程；v1 不拦截本地事件（壳内控件照常可用）。sendInput 逐事件同步直发（微秒级）。
- **生命周期**：connect（后台线程握手）→ startMedia(sink, audio:true) → 运行中 →
  stopMedia（断开/关窗，幂等）或 onSessionLost（终态提示；**v1 不自动重连**，壳驱动语义）。
- **字节序依据**：UDL 明确 BGRA8 非预乘（hermitix.udl:99）。CGImage 无 BGRA 通道解释，
  故渲染队列里做 B↔R 字节交换后用 .last（RGBA 非预乘）+ deviceRGB——这是无歧义的正确
  组合；若首跑红蓝互换，说明对端实际是 RGBA，去掉交换段即可（检查清单第 2 条）。

## 5. 与 hermitix.swift 生成签名的对照清单

逐一对齐 bindings/swift/hermitix.swift（2140 行生成物；括号内为该文件行号）：

| 生成签名 | 壳调用点 |
|---|---|
| connect(addr: String, pin: String) throws -> Session（:2033） | ShellController.connectClicked（后台） |
| listHosts(timeoutMs: UInt64) throws -> [DeviceEntry]（:2054） | ShellController.refreshDevices（1500ms） |
| coreVersion() -> String（:2044） | ShellController.start（版本自检） |
| Session.sessionIdHex() / peerAddr() / epoch()（:726/:703/:693） | 连接成功 StatusPill + 设置面板信息行 |
| Session.startMedia(sink: MediaSink, audio: Bool) throws（:748） | onConnected（audio:true） |
| Session.stopMedia() throws（:759） | teardownSession / windowWillClose |
| Session.setAudioEnabled(on: Bool) throws（:736） | SettingsPanel 音频开关（P10 一期接线；start 时 audio:true 不变） |
| Session.sendInput(event: InputDto) throws -> UInt64（:715） | InputBridge.send |

P10 一期非 FFI 增项：流化 overlay 会话统计（fps/字节率）= 壳侧 VideoRenderer.sampleStats()
显示侧自测（Session 协议无统计方法，零协议改动）；epoch 仍 = Session.epoch()。

MediaSink 5 回调（protocol :1683-1710，实现见 MediaSinkBridge.swift）：

| 生成方法 | 壳处理 |
|---|---|
| onVideoFrame(frameId: UInt64, width: UInt32, height: UInt32, data: Data) | 深拷贝→帧槽→渲染队列 |
| onVideoError(code: UInt16, message: String) | 状态行非模态 |
| onAudioFrame(seq: UInt64, pcm: Data) | 深拷贝→环形缓冲→引擎播放 |
| onInputNack(seq: UInt32, reason: String, code: UInt16) | 状态行非模态 |
| onSessionLost(code: UInt16, message: String) | 主线程终断提示（不自动重连） |

InputDto 13 字段（struct :940-1020，memberwise init 全参）：kind: InputKind、
nx/ny: Float、button: UInt8、down: Bool、dx/dy: Int32、key: String?、
mods: UInt8、phase: InputPhaseDto?、touchId: UInt32、touchPhase: InputTouchPhaseDto?、
pressure: Float。InputBridge 只填各 kind 必填字段，其余零值（缺必填 = InvalidArgument，
hermitix.udl:122-125）。

枚举 case（生成物命名，注意 camelCase 化）：InputKind（:1420）.mouseMove/.mouseButton/
.scroll/.key/.chord/.touch；InputPhaseDto（:1521）.down/.up/.tap；
InputTouchPhaseDto（:1602）.down/.moveFinger/.up（v1 未用）。

HermitixFfiError 13 变体（:1153-1222，均带 code: UInt16, message: String）：
InvalidArgument/Protocol/Capture/Encode/Decode/Media/Config/Discovery/Input/Network/
PinMismatch/PinLocked/TrustRevoked——ErrorText.swift 全变体 switch 映射话术，
关键码：0x1003 配对码不一致（可重试）/0x1004 已锁定（message 含秒数）/0x9002 互信撤销。

修饰位掩码（model.rs:53-56，chord.mods）：0x01 CTRL / 0x02 ALT / 0x04 SHIFT / 0x08 WIN。
键名表 = 主机 key_from_name 接受集（hermitix-input/src/lib.rs:389-472）：a-z、0-9、
space、enter、esc、tab、backspace、shift/ctrl/alt/win、方向键、f1-f12、home/end/
pageup/pagedown/insert/delete/printscreen、kp_0-kp_9；表外键壳侧跳过（不发=不吃 Nack）。
