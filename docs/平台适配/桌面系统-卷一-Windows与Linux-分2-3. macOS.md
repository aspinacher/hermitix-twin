# 桌面系统-卷一-Windows与Linux（分2/2 · 3. macOS）

> 按规则 22（单文档 ≤15,000 UTF-8 字节）拆出。母文件为索引。

## 3. macOS

### 3.1 UI 方案

GTK4 Quartz backend，`AdwApplicationWindow` 遵循 macOS 菜单栏习惯（`gtk4::gio::Menu` 映射到原生顶栏）。屏幕录制权限引导页用 `NSWorkspace` 打开系统设置对应面板：`open "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"`。

### 3.2 捕获 API

- **ScreenCaptureKit**（macOS 12.3+，首选）：`SCShareableContent.getShareableContent()` 枚举显示器/窗口，`SCContentFilter` 指定目标，`SCStreamConfiguration` 设 `width`/`height`/`pixelFormat`（`kCVPixelFormatType_32BGRA`）、`capturesAudio`/`excludesCurrentProcessAudio`，`SCStream` 通过 `SCStreamOutput` 回调输出 `CMSampleBuffer`。游标 `showsCursor = true`。HDR（P4）配置 `colorSpace = .hdr10` 并读取 `EDR` 元数据。
- **回退 CGDisplayStream**（macOS 12 以下）：`CGDisplayStreamCreateWithDispatchQueue()`，已废弃但兼容旧系统。
- **权限**：`CGPreflightScreenCaptureAccess()` 检测，`CGRequestScreenCaptureAccess()` 触发 TCC 弹窗（macOS 14+ 可重置）；用户需在「系统设置 → 隐私与安全性 → 屏幕录制」勾选 Hermitix。**注意**：应用重新签名导致 TCC 重置，升级后需重新授权。

### 3.3 编码 / 解码 API

- 编码：**VideoToolbox** `VTCompressionSessionCreate()`，`kCMVideoCodecType_H264`/`kCMVideoCodecType_HEVC`，`kVTCompressionPropertyKey_RealTime = true`，`kVTCompressionPropertyKey_ProfileLevel = kVTProfileLevel_HEVC_Main10_AutoLevel`（HDR）。Apple Silicon 媒体引擎与 T2 提供低延迟硬件编码。FFmpeg 用 `h264_videotoolbox`/`hevc_videotoolbox`。
- 解码：`VTDecompressionSessionCreate()` 或 `AVSampleBufferDisplayLayer`，FFmpeg `-hwaccel videotoolbox`。渲染走 `GtkGLArea` + `IOSurface` → OpenGL 纹理（CVOpenGLESTextureCache）。

### 3.4 输入注入权限

`CGEventPost(kCGHIDEventTap, event)` + `CGEventCreateKeyboardEvent()`/`CGEventCreateMouseEvent()`。**必须**获得辅助功能权限（Accessibility）：`AXIsProcessTrustedWithOptions([kAXTrustedCheckOptionPrompt: true])`，TCC 服务 `kTCCServiceAccessibility`，用户在「隐私与安全性 → 辅助功能」授权（P6）。手柄用 **Game Controller framework**：`GCController` 枚举已配对 MFi/Xbox/PS 手柄做 Client；Host 端虚拟手柄受限于 macOS，采用「键盘映射 + HID 报告」方案（`IOHIDDevice` 自定义设备），或被 Steam Input 接管（P5）。

### 3.5 音频

- 系统回环：macOS 14.4+ 用 **Core Audio Process Tap**（`AudioHardwareCreateProcessTap`，`kAudioTapProperty...`）直接采集进程/系统输出；旧版本需虚拟声卡 **BlackHole**（`BlackHole2ch`/`BlackHole16ch`），通过 `AudioUnit` 的 `kAudioUnitSubType_RemoteIO` 采集，16ch 版本支持 5.1/7.1（P3）。
- Client 播放：`AVAudioEngine` + `AVAudioPlayerNode`，或 `AudioQueue`。

### 3.6 打包与安装权限引导

- `.app` bundle + **代码签名与公证**：`codesign --deep --force --sign "Developer ID Application: ..." --options runtime --entitlements entitlements.plist Hermitix.app`，`xcrun notarytool submit Hermitix.dmg --keychain-profile ... --wait`，`xcrun stapler staple`。
- 分发 `.dmg`（`hdiutil create`）或 `.pkg`（`pkgbuild --root ... --install-location /Applications`，`productbuild`）。Homebrew Cask 渠道。
- Hardened Runtime entitlements 需 `com.apple.security.device.audio-input`（若采集麦克风）、`com.apple.security.files.user-selected.read-write`；屏幕录制与辅助功能靠 TCC 用户授权，无对应 entitlement 自动化开关。

### 3.7 已知限制

- **TCC 重置**：每次签名变更/升级后屏幕录制与辅助功能授权丢失，需引导用户重新勾选（P6）。
- **ScreenCaptureKit 仅 12.3+**：旧系统退回 CGDisplayStream，无 `excludesCurrentProcessAudio`，音频需虚拟声卡。
- **Apple Silicon 虚拟手柄**：无法像 Windows ViGEm 那样注入 XInput，依赖 Steam Input 或键盘映射（P5）。
- **公证被拒**：未签名/未公证应用被 Gatekeeper 拦截（`spctl --assess` 返回 `rejected`），必须走签名公证流程。

### 3.8 平台验收清单

- [ ] ScreenCaptureKit 授权弹窗 + 系统设置跳转；升级后 TCC 重置有引导文案（P6）。
- [ ] H.264/HEVC VideoToolbox 硬编解码正常，HDR10 EDR 元数据端到端保留（P4）。
- [ ] 辅助功能授权后 CGEventPost 可注入游戏；手柄经 Game Controller/Steam Input 可用（P5）。
- [ ] BlackHole 16ch 采集 5.1 声道正确（P3）；14.4+ Process Tap 路径可用。
- [ ] `.app`/`.dmg`/`.pkg` 签名公证通过 `spctl --assess --type execute`；Homebrew Cask 可装。
- [ ] 局域网发现与唤醒功能正常（P7）。

---

