# Hermitix Twin — macOS 壳 P8 时代存档（README-P10-MOONLIGHT.md 乙部）

> 由来（2026-12-17 · v3 双板任务）：README-P10-MOONLIGHT.md 需新增 A.6 双板修订记录，而距
> 15,360B 红线仅余约 20B → 按「先拆分再增量」纪律，乙部整体迁至本文件。内容原样、原节号保留。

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
