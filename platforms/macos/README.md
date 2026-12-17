# Hermitix Twin — macOS Swift 客户端壳（P8）

> ## ⚠️ 未验证声明（盲写）
> 本壳在**无 Swift 工具链**的环境中盲写：代码未经编译、未经运行、未对真实 Host 联调。
> **预期首次构建会报错**——这是已知且被接受的状态。请把首编错误清单（原样粘贴即可）
> 发回主会话迭代；拿不准的 API 细节全部集中在文末「首编检查清单」，反馈时请对照。
> 工程纪律：只用 macOS 13+ 长期稳定 API，不碰私有 API；签名以生成物
> bindings/swift/hermitix.swift 为准（对照清单已迁至 README-P8-ARCHIVE.md），严禁凭记忆猜测。

> 📦 章节拆分（2026-12-17·文档尺寸红线；v3 双板任务二次拆分）：原 §0 二审修订记录 / §4 架构线程模型 / §5 生成签名对照清单 → [README-P8-ARCHIVE.md](README-P8-ARCHIVE.md)；原 §0.5 P10 修订记录（规范对照 + 决策 D1-D10 + 零回归对照 + v3 A.6 双板）→ [README-P10-MOONLIGHT.md](README-P10-MOONLIGHT.md)。本文件只保留用户首编必需内容（前置/运行/工程结构/首编检查清单 1-20/已知限制/排障速查）；其余节号沿用原 README，历史引用不受影响。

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
    ├── main.swift                # NSApplication 入口（v3：启动 Theme.apply 恢复主题；原深色外观硬编码废除）
    ├── ShellController.swift     # 页面编排（浏览磁贴↔流化）/连接生命周期/StatusPill 接线
    ├── Theme.swift               # v3 双板唯一源（浅色默认 §1.1 / 暗板=v2 保留；Theme.* 计算属性自动跟随）+ 外观代理 + 重着色编排扩展
    ├── StatusPill.swift          # §3.5 底部居中状态 pill（3-4s 自隐，错误可驻留）
    ├── HostTileView.swift        # §3.1 HostTile 磁贴 + 自适应网格（自定义 NSView+CALayer）
    ├── HostListView.swift        # v2.1 §3.1 设备列表行视图（列表模式）+ 视图模式接线扩展（平铺 ⇄ 列表、默认平铺）
    ├── AppGridView.swift         # ②e AppTile 应用网格（首字母占位砖+名；桌面磁贴恒首位；页面=主机标签/断开幽灵钮/加载提示）
    ├── StreamingOverlay.swift    # §3.2 流化 overlay（顶主机名+统计默认隐，v2 开关/底断开+gear，3s 自隐）
    ├── CardWindows.swift         # §3.3/3.4 无边框子卡片窗口基建（canBecomeKey、居中、圆角）
    ├── PairingCard.swift         # §3.3 配对居中卡（6 位等宽输入+确认/取消+卡内错误）
    ├── SettingsPanel.swift       # §3.4 设置模态面板（会话信息/音频/全屏/显示统计/自动刷新/主题行 浅色-深色-跟随）
    ├── MediaSinkBridge.swift     # MediaSink 壳实现（5 回调，背压纪律）
    ├── VideoRenderer.swift       # 最新帧槽 + 串行渲染队列 + BGRA→RGBA + CGImage + ≤30fps + 统计计数
    ├── AudioRing.swift           # 线程安全环形缓冲（2s 容量，满丢最旧）
    ├── AudioOutput.swift         # AVAudioEngine + AVAudioSourceNode 拉式播放
    ├── InputBridge.swift         # NSEvent 本地监控 → InputDto → sendInput
    ├── ErrorText.swift           # HermitixFfiError → 用户话术（循鸿蒙 demo 语义）
    └── FFIError.swift            # 错误收敛辅助（自 ShellController 拆出——800 行上限；语义零改动）
```

生成绑定里的 canImport(hermitixFFI) 条件导入与 C target 模块名对齐；模块映射见
hermitixFFI.modulemap（module hermitixFFI { header "hermitixFFI.h" ... }）。

## 6. 已知限制（v1）

- 渲染走 NSImageView（非 Metal/AVSampleBufferDisplayLayer）：高分辨率高帧率会吃 CPU，
  每帧一次 BGRA→RGBA 交换 + CGImage 构造；升级项：双缓冲 + Metal。
- 输入为**本地事件**（窗口聚焦才采集）；全局采集（CGEvent tap）+「辅助功能」权限为后续项。
- 无 .app bundle（裸可执行，Dock 图标/权限描述 plist 缺失）；单显示器假设（归一化坐标
  基于视频显示区，不处理多屏缩放/DPI 差异）。
- onSessionLost 不自动重连（壳驱动语义，设计 §2.1/O2）；重连 = 手动再点「连接」。
- PIN 强制 6 位数字（循鸿蒙 demo）；无 PIN 模式（pin 传空串，UDL 允许）需改 PairingCard.confirmTapped 校验。
- 键盘映射假设 US ANSI 键码；符号键主机表未收录故不发；chord/裸修饰需协议 v2，
  旧对端回 Protocol 码（壳给一次性提示后继续用无修饰按键与鼠标）。
- 关窗时 stopMedia 在主线程 join 三线程（通常毫秒级；极端情况核心看门狗 12s）。
- 会话统计（fps/字节率）为壳显示侧自测（无 FFI 统计方法，零协议改动），非主机上报（D2）。
- 设置面板仅流化中可达（§3.4 壳无常驻导航；「3s 自动刷新」另保留浏览页头部，D5）。
- ESC 不绑退出流化（esc 在主机键表内，D1）；退出 = overlay 断开按钮（即确认）。
- 磁贴网格窗口改尺寸不即时重排（3s 轮询 reload 兜底）。
- ②e 应用网格 v1 形态=首字母占位砖（无封面：远程封面=待验证 V1+artwork 传输协议缺 → backlog）；
  无运行态点（AppEntry 无 running 字段 → backlog）。
- ②e 网格期主机缺省采桌面（音频静音：startMedia audio:false，进流化 setAudioEnabled(true) 开门控）；
  网格期键鼠不回传（输入仅流化期启用）。暂停采集协议 = backlog。
- 主题切换入口 = 设置面板（仅流化中可达，D5 同限制）；跟随系统的 palette 在切换时解析，运行时系统外观
  变化经外观代理兜底（清单第 19 条）。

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
11. **NSApp 深色外观**（main.swift）：NSAppearance(named: .darkAqua) 为 10.14+ 稳定 API；
    返回 optional——nil（极老系统）则跳过（窗口 backgroundColor 仍生效）。
12. **无边框子卡片窗口**（CardWindows.swift）：ChildCardWindow 覆写 canBecomeKey/canBecomeMain +
    主窗 addChildWindow(ordered: .above) + 居中定位；若焦点/文本输入异常 → 备选 = 改 beginSheet
    模态（失去居中、功能等价）。ESC 卡片取消依赖 cancelOperation 覆写；不触发时「取消/关闭」
    按钮兜底。
13. **窗口圆角**（CardWindows.swift）：isOpaque=false + backgroundColor=.clear +
    contentView.layer.cornerRadius/masksToBounds；若边角露黑/白边 → 查 hasShadow 与窗口层级。
14. **渐变底纹方向**（StreamingOverlay.swift）：上 scrim startPoint(0.5,1)→endPoint(0.5,0)、
    下 scrim 反向（按 CALayer 单位坐标 y-up 假设）；若渐变反向 → 交换两点坐标。
15. **StatusPill 高度**（StatusPill.swift）：换行标签用 preferredMaxLayoutWidth + sizeToFit 估高，
    宽度触顶用 cell.cellSize(forBounds:) 兜底重算；若高度不准 → 退固定单行高 + 尾 truncation。
16. **设置面板控件**（SettingsPanel.swift / PairingCard.swift）：NSSwitch 定位用 intrinsicContentSize
    （若为零退 44×24 显式尺寸）；monospacedSystemFont(ofSize:weight:) 为 10.15+；
    placeholderAttributedString 为 12+（.kern 字距）——任一编译不过退化为普通 placeholder/系统字体。
17. **全屏开关**（SettingsPanel + ShellController delegate）：window.toggleFullScreen 需
    titled+resizable（已加）；windowDidEnterFullScreen/ExitFullScreen 同步回显；首编异常则
    去掉该设置项、其余保留。
18. **应用网格页**（AppGridView.swift）：layer 画法同 HostTileView；首字母垂直不居中 → 调
    AppTileView.relayout 的 y（按单行高 40 假设）；断开幽灵钮无响应 → 查 AppGridPage.reposition
    与 autoresizing 边距；磁贴单击不触发 → 查 NSTrackingArea/mouseDown 链。
19. **双板/外观三态**（Theme.swift/SettingsPanel.swift）：NSApp.appearance = aqua/darkAqua/nil
    （nil=跟随系统；NSAppearance(named:) optional 跳过保留）；NSSegmentedControl
    selectedSegment ↔ ThemeChoice.rawValue 映射（0/1/2）；viewDidChangeEffectiveAppearance
    于系统外观变化时触发（跟随系统兜底）。首编若主题不跟随/分段位置错 → 先查这三点。
20. **视图切换**（HostListView.swift/ShellController.swift）：SF Symbols
    systemSymbolName（macOS 11+）"square.grid.2x2"/"list.bullet" 返回 optional——nil 或编译错 →
    退 setLabel("平铺"/"列表")；行视图自绘（非 NSCollectionView），行点击不触发 → 查
    NSTrackingArea/mouseDown 链（同第 18 条）；视图模式持久键 = deviceListTile（缺省=平铺）。
21. **持久身份目录**（阶段 1b）：connect 第三参 = ~/Library/Application Support/
    HermitixTwin（identity.key 落此处；空串 = 回落 app_data_dir）。首编若 connect 签名或
    FileManager 报错 → 对照生成物 hermitix.swift 的 connect(addr:pin:identityDir:)。

## 8. 排障速查

| 现象 | 先看 |
|---|---|
| 启动即 dyld 报错（找不到 libhermitix_bindings） | 脚本第③步是否复制 Libs/；rpath 是否写入 |
| 启动即 UniFFI checksum fatalError | 清单第 5 条（重新 gen-bindings + 重跑脚本） |
| 发现不到主机 | 与 Host 同网段；Host 已选「我要投屏」；macOS 防火墙允许入站 |
| 连接超时 | 状态行话术已提示查防火墙；码 0x8xxx = NET 域 |
| 有声音无画面 / 有画面无声音 | 分别看状态行音频错误提示；AudioOutput.start 返回值 |
| 键鼠无回传 | 窗口是否聚焦（v1 本地事件）；状态行是否有「输入发送失败」 |
| StatusPill 不显示 | setStatus 是否在主线程调用；show() 内部已 bringSubviewToFront，仍被挡 → 查子视图顺序 |
| 配对卡输入不进字 | 清单第 12 条（borderless 子窗焦点）；备选 beginSheet |
| overlay 不出现/不隐藏 | 清单第 14 条（渐变方向）；确认视频容器与 overlay 的 NSTrackingArea 都装了 |
| 连接后是网格页非视频页 | ②e 新流程：点磁贴才进流化；pill「应用目录不可用」=主机旧版/listApps 失败（已自动串流桌面） |
