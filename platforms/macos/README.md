# Hermitix Twin — macOS Swift 客户端壳（P8）

> ## ⚠️ 未验证声明（盲写）
> 本壳在**无 Swift 工具链**的环境中盲写：代码未经编译、未经运行、未对真实 Host 联调。
> **预期首次构建会报错**——这是已知且被接受的状态。请把首编错误清单（原样粘贴即可）
> 发回主会话迭代；拿不准的 API 细节全部集中在文末「首编检查清单」，反馈时请对照。
> 工程纪律：只用 macOS 13+ 长期稳定 API，不碰私有 API；签名以生成物
> bindings/swift/hermitix.swift 为准（对照清单见第 5 节），严禁凭记忆猜测。

## 0. 二审修订记录（2026-12-17）

独立二审（macos-shell-reviewer：对照生成物逐行 + SDK 细节外部权威源核验）发现并已修复：

- **B1/B2** AudioOutput render 闭包：bufferList 导入为非可选（去条件绑定）；AudioBuffer 字段名 `.data` → `.mData`；
- **B3** Package.swift：裸 `-rpath` 被 swiftc 拒 → `-Xlinker -rpath -Xlinker`；
- **B4** modulemap `use "_Builtin_std*"` 在 Xcode 26/27 击穿 canImport（uniffi #2917、0.33 未修）→ 脚本复制时剥离该两行（**需真机首编验证**——盲审唯一不能闭环项；若首编仍报 `cannot find type 'RustBuffer'` 级联 → 走备选 B：删复制行、让 SwiftPM 自动合成 modulemap）；
- **M1** InputBridge：空格键永不发送 → `chars == " "` 映射 `"space"`（主机接受集成员 lib.rs:427）；
- **MINOR** #1 activate 弃用分支、#2 关窗竞态 stopMedia 清理、#3 PIN 仅收 ASCII 数字。

其余文件零发现或仅 MINOR（ShellController 全部 FFI 签名与生成物相符；ErrorText/AudioRing/MediaSinkBridge/VideoRenderer 零发现）；线程纪律与生命周期审查通过。修复后预期首编通过概率高——仍报错请照清单原样发回。

## 1. 前置条件

- macOS 13（Ventura）及以上；
- Rust stable（cargo，rustup.rs 安装）；
- Xcode Command Line Tools（swift/swift build）：xcode-select --install；
- 测试用 Host：另一台装了 Hermitix Twin 桌面端的机器，处于「我要投屏」状态。

### 1.5 把仓库弄到 Mac

仓库当前在 Windows 开发机（未推送远端）。两种途径：
1. **目录复制**（最简）：把 `hermitix-twin` 整目录拷到 Mac，**排除 `target/` 与 `.localdata/`**
   （构建产物与 Android 工具链，合计十几 GB，无需带走）；
2. **远端推送**：若配置了远端仓库，push 后在 Mac clone。

> 注意：git 将本仓库全部文件记为 644（Windows 约定）——复制/克隆后脚本无执行位，
> **凡脚本调用一律用 `bash scripts/...` 前缀**。

## 2. 运行（脚本方式，推荐）

```bash
# 仓库根目录；首次会自动 cargo build + 同步绑定 + 起窗口
bash scripts/run-macos-shell.sh            # debug
bash scripts/run-macos-shell.sh --release  # release
```

脚本做四件事：① cargo build -p hermitix-bindings（宿主默认 target；arm64/x86_64
通用二进制可加 --target 双编 + lipo，v1 从简）；② 把 bindings/swift/ 的
hermitix.swift / hermitixFFI.h / hermitixFFI.modulemap 复制进包内（保证与
gen-bindings.sh 产物一致——**不要手改包内副本**，真相源在仓库根）；③ dylib 复制到
platforms/macos/Libs/（Package.swift 用 -L<绝对路径> 链接并写 rpath）；
④ swift run HermitixShell。

### 手动等价步骤（排查用）

```bash
cargo build -p hermitix-bindings
cd platforms/macos
cp ../../bindings/swift/hermitix.swift Sources/HermitixShell/hermitix.swift
cp ../../bindings/swift/hermitixFFI.h Sources/hermitixFFI/include/hermitixFFI.h
cp ../../bindings/swift/hermitixFFI.modulemap Sources/hermitixFFI/include/module.modulemap
mkdir -p Libs && cp ../../target/debug/libhermitix_bindings.dylib Libs/
swift run HermitixShell
```

## 3. 工程结构

```
platforms/macos/
├── Package.swift                  # swift-tools 5.7；C target hermitixFFI + 可执行 HermitixShell
├── Sources/hermitixFFI/          # C target：shim.c（占位）+ include/{hermitixFFI.h, module.modulemap}（脚本同步）
└── Sources/HermitixShell/
    ├── hermitix.swift            # 生成绑定（脚本同步，勿手改）
    ├── main.swift                # NSApplication 入口
    ├── ShellController.swift     # 窗口/设备列表/PIN/连接生命周期/状态行
    ├── MediaSinkBridge.swift     # MediaSink 壳实现（5 回调，背压纪律）
    ├── VideoRenderer.swift       # 最新帧槽 + 串行渲染队列 + BGRA→RGBA + CGImage + ≤30fps
    ├── AudioRing.swift           # 线程安全环形缓冲（2s 容量，满丢最旧）
    ├── AudioOutput.swift         # AVAudioEngine + AVAudioSourceNode 拉式播放
    ├── InputBridge.swift         # NSEvent 本地监控 → InputDto → sendInput
    └── ErrorText.swift           # HermitixFfiError → 用户话术（循鸿蒙 demo 语义）
```

生成绑定里的 canImport(hermitixFFI) 条件导入与 C target 模块名对齐；模块映射见
hermitixFFI.modulemap（module hermitixFFI { header "hermitixFFI.h" ... }）。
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
| Session.sessionIdHex() / peerAddr() / epoch()（:726/:703/:693） | 连接成功状态行 |
| Session.startMedia(sink: MediaSink, audio: Bool) throws（:748） | onConnected（audio:true） |
| Session.stopMedia() throws（:759） | teardownSession / windowWillClose |
| Session.setAudioEnabled(on: Bool) throws（:736） | v1 未接 UI（start 时 audio:true 已覆盖） |
| Session.sendInput(event: InputDto) throws -> UInt64（:715） | InputBridge.send |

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
## 6. 已知限制（v1）

- 渲染走 NSImageView（非 Metal/AVSampleBufferDisplayLayer）：高分辨率高帧率会吃 CPU，
  每帧一次 BGRA→RGBA 交换 + CGImage 构造；升级项：双缓冲 + Metal。
- 输入为**本地事件**（窗口聚焦才采集）；全局采集（CGEvent tap）+「辅助功能」权限为后续项。
- 无 .app bundle（裸可执行，Dock 图标/权限描述 plist 缺失）；单显示器假设（归一化坐标
  基于视频显示区，不处理多屏缩放/DPI 差异）。
- onSessionLost 不自动重连（壳驱动语义，设计 §2.1/O2）；重连 = 手动再点「连接」。
- PIN 强制 6 位数字（循鸿蒙 demo）；无 PIN 模式（pin 传空串，UDL 允许）需改 connectClicked 校验。
- 键盘映射假设 US ANSI 键码；符号键主机表未收录故不发；chord/裸修饰需协议 v2，
  旧对端回 Protocol 码（壳给一次性提示后继续用无修饰按键与鼠标）。
- 关窗时 stopMedia 在主线程 join 三线程（通常毫秒级；极端情况核心看门狗 12s）。

## 7. 首编检查清单（盲写不确定点，反馈请对照）

1. **AVAudioSourceNode render block 签名**（AudioOutput.swift）：本壳按
   （AVAudioNode, AVAudioTime, frameCount 标量, UnsafeMutablePointer<AudioBufferList>?）-> OSStatus
   书写。若报类型错：frameCount 若为指针，改 Int(frameCount.pointee)；bufferList 若非可选，
   去掉 guard let ... = bufferList 改用原值。init 若报 label 错，
   试 AVAudioSourceNode(format: fmt, render: { ... }) 显式形式。
2. **视频字节序**：本壳做 BGRA→RGBA 交换 + CGImageAlphaInfo.last（依据 UDL BGRA8 非预乘 +
   CGImage 无 BGRA 解释）。若画面红蓝互换 → 对端实际 RGBA，删交换段；
   若全黑/花屏 → 按实际像素反馈判断是否改 CGImageAlphaInfo.noneSkipLast。
3. **NSEvent.EventTypeMask 成员名**（InputBridge.install）：用了 .keyDown/.keyUp/
   .flagsChanged/.mouseMoved/.leftMouseDragged/.rightMouseDragged/.leftMouseDown/
   .leftMouseUp/.rightMouseDown/.rightMouseUp/.scrollWheel。若某成员报不存在，
   按编译器候选名替换（NSEventType 口径）。
4. **SwiftPM C target 模块**：若报 no such module hermitixFFI——检查脚本是否把 modulemap
   复制为 Sources/hermitixFFI/include/module.modulemap（文件名必须是 module.modulemap），
   以及 Package.swift target 名 = 模块名 = hermitixFFI。
5. **dylib 链接/版本**：library not found for -lhermitix_bindings → 没跑脚本（Libs/ 缺失）；
   运行期 UniFFI contract version mismatch / API checksum mismatch fatalError →
   先 bash scripts/gen-bindings.sh 重新生成再跑本脚本（UDL 与生成物版本必须一致）。
6. **鼠标归一化方向**：ny 按「左上原点」翻转（AppKit 左下 → 主机屏幕约定）。若主机光标
   上下镜像，去掉 InputBridge.normalizedCoords 里的 1.0 - 。
7. **滚轮格数换算**：scrollingDelta 四舍五入到格（触控板连续值近似）。若格数偏差大，
   调整 InputBridge.sendScroll 的换算系数。
8. **键盘键码表**：特殊键按 US ANSI 键码（53=esc 等）。非 US 布局或键码不符时，
   按「系统设置 → 键盘」实际布局反馈调整。
9. **Package.swift #filePath**：需要 Swift 5.3+（Xcode 14+ 的 CLT 均满足）；
   极老工具链报 #filePath 错时改为手动 -L 绝对路径。
10. **Data 零拷贝**：生成代码的 Data 是 Rust 缓冲零拷贝视图（bytesNoCopy/.none），
    回调返回即失效——壳已在 VideoRenderer.submit/AudioRing.push 前深拷贝；
    若出现花屏/崩溃先查这条链路是否被后续改动破坏。

## 8. 排障速查

| 现象 | 先看 |
|---|---|
| 启动即 dyld 报错（找不到 libhermitix_bindings） | 脚本第③步是否复制 Libs/；rpath 是否写入 |
| 启动即 UniFFI checksum fatalError | 清单第 5 条（重新 gen-bindings + 重跑脚本） |
| 发现不到主机 | 与 Host 同网段；Host 已选「我要投屏」；macOS 防火墙允许入站 |
| 连接超时 | 状态行话术已提示查防火墙；码 0x8xxx = NET 域 |
| 有声音无画面 / 有画面无声音 | 分别看状态行音频错误提示；AudioOutput.start 返回值 |
| 键鼠无回传 | 窗口是否聚焦（v1 本地事件）；状态行是否有「输入发送失败」 |
