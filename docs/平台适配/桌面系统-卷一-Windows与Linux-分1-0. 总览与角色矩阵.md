# 桌面系统-卷一-Windows与Linux（分1/2 · 0. 总览与角色矩阵）

> 按规则 22（单文档 ≤15,000 UTF-8 字节）拆出。母文件为索引。

# 桌面系统适配（Windows / Linux / macOS / FreeBSD） · 卷一-Windows与Linux

> 自 `桌面系统.md` 按规则 22 拆出。母文件为索引。

## 0. 总览与角色矩阵

| 平台 | UI 方案 | 角色 | 捕获技术 | 硬件编码 | 输入注入 | 打包 |
| --- | --- | --- | --- | --- | --- | --- |
| Windows 10/11 | GTK4 + libadwaita（Win32 窗口） | Host + Client | WGC / DXGI Duplication | NVENC / QSV / VCN | SendInput + ViGEmBus | MSIX / NSIS |
| Linux (X11/Wayland) | GTK4 + libadwaita | Host + Client | xdg-desktop-portal / wlroots / DRM-KMS | VA-API / NVENC / V4L2 M2M | XTest / RemoteDesktop portal / uinput | Flatpak / AppImage / deb/rpm |
| macOS 12+ | GTK4（Quartz backend） | Host + Client | ScreenCaptureKit | VideoToolbox | CGEventPost + GCController | .app / .dmg / .pkg |
| FreeBSD 13+ | GTK4（X11 backend） | Host + Client | XDamage / XComposite | VA-API / 软件 libx264 | XTest / evdev | pkg / ports |

构建时通过 Cargo feature 裁剪：`--features win32`、`--features linux-x11`/`linux-wayland`、`--features macos`、`--features freebsd`。互斥后端用编译期 `cfg` 隔离，避免把 Windows SDK 链带进 Linux 包。

---

## 1. Windows

### 1.1 UI 方案

GTK4 官方 Windows 发行版（MSYS2 `mingw-w64-x86_64-gtk4`）提供 Win32 backend。窗口通过 `gtk4::Application` 创建，首启引导页用 libadwaita `AdwCarousel` 分步讲权限；Host 面板用 `AdwPreferencesWindow` + `AdwExpanderRow` 列出显示器/窗口/应用。托盘图标用 `gtk4::StatusIcon` 在 Windows 上映射为 Shell NotifyIcon，支持「最小化到托盘 + 一键开 Host」。

### 1.2 捕获 API

- **首选 Windows Graphics Capture（WGC）**：`Windows.Graphics.Capture` WinRT API，`GraphicsCapturePicker.PickSingleItemAsync()` 弹出系统授权（选择屏幕或窗口），无需管理员权限。用 `Direct3D11CaptureFramePool.CreateFreeThreaded()` 拿到 `IDirect3DSurface`，零拷贝到 NVENC/QSV。游标通过 `CaptureSession.IsCursorCaptureEnabled = true` 捕获，边界通过 `IsBorderRequired = false` 去掉黄框（Win11 支持）。
- **兼容回退 DXGI Desktop Duplication**：`IDXGIOutputDuplication`（DXGI 1.2+），`AcquireNextFrame()` 拿纹理，适合无窗口授权场景，但 UAC 安全桌面、锁屏下失效。HDR 用 `DXGI_FORMAT_R16G16B16A16_FLOAT` + `AdvancedColorInfo` 读取 `AdvancedColorKind`。
- **窗口枚举**：`GetDisplayPixels`/`EnumWindows` + `DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS)` 做窗口缩略图预览。

### 1.3 编码 / 解码 API

- 编码：FFmpeg 走 `h264_nvenc`/`hevc_nvenc`（NVIDIA，`NVENC` SDK 或 `nv-codec-headers`）、`h264_qsv`/`hevc_qsv`（Intel Media SDK 的继任 oneVPL，`libvpl`）、`h264_amf`（AMD）。运行时按 `GPUVendor` 探测选路，失败回退 `libx264` 软件编码（预设 `ultrafast` + `tune=zerolatency`）。
- 解码（Client）：D3D11VA（`av_hwdevice_ctx_create(AV_HWDEVICE_TYPE_D3D11VA)`）配合 `hevc`/`h264` 硬解，渲染走 `GtkGLArea` 共享 D3D11 纹理（DXGI 互操作 `ID3D11Texture2D` → `EGL` 外部纹理）。
- HDR（P4）：捕获端读 `DisplayAdvancedColorInfo`，编码端用 HEVC Main10 + ` mastering display metadata`（`AV_FRAME_DATA_MASTERING_DISPLAY_METADATA`），Client 端 D3D11 swapchain 设 `DXGI_COLOR_SPACE_RGB_FULL_HDR10_2020`。

### 1.4 输入注入权限

键盘鼠标用 `SendInput()`，`INPUT` 结构填 `KEYEVENTF_SCANCODE`/`MOUSEEVENTF_MOVE`。**UIPI 限制**：注入进程完整性级别必须 ≥ 目标窗口；对以管理员运行的游戏，Hermitix 必须同样提权，manifest 声明 `requireAdministrator`，或提供「以管理员身份运行」快捷方式（P6）。手柄用 **ViGEmBus**（INF + WHQL 签名内核驱动，`ViGEmClient` 创建 `Xbox360Controller`/`DualShock4Controller`），实现 XInput 兼容虚拟手柄（P5）。检测驱动缺失时引导安装 `ViGEmBusSetup_x64.msi`，错误码 `ERROR_FILE_NOT_FOUND (2)` / `ERROR_ACCESS_DENIED (5)` 分级提示。

### 1.5 音频

Host 回环采集用 **WASAPI loopback**：`IMMDeviceEnumerator::GetDefaultAudioEndpoint(eRender, eMultimedia)` → `IAudioClient::Initialize(AUDCLNT_STREAMFLAGS_LOOPBACK)` → `IAudioCaptureClient::GetBuffer()`。多声道 5.1（P3）通过 `WAVEFORMATEXTENSIBLE` 的 `dwChannelMask = SPEAKER_FRONT_LEFT|...|SPEAKER_BACK_CENTER` 保留声道布局，编码用 AAC 5.1（`libfdk_aac` 或 `aac_at`）或 Opus 多流。无物理回环设备时引导安装 Steam Streaming Speakers / VB-CABLE 虚拟声卡。Client 播放用 WASAPI 事件驱动 `IAudioRenderClient`。

### 1.6 打包与安装权限引导

- **MSIX**（推荐）：`makeappx pack` + `signtool sign`，声明 `capability: graphicsCapture`（若走 picker 则用户授权即可，无需声明）、`internetClient`/`privateNetworkClientServer`。侧载用 `Add-AppxPackage -Path Hermitix.msix`；自签名证书需 `Import-Certificate -CertStoreLocation Cert:\LocalMachine\Root`。
- **NSIS / Winget**：免签名 installer，写 `HKCU\Software\Hermitix` 配置。防火墙规则由安装时添加，默认仅开主端口：`netsh advfirewall firewall add rule name="Hermitix" dir=in action=allow protocol=UDP localport=48010`。启用 Moonlight 兼容层（feature `compat`，默认关闭）时，追加兼容端口 `47984`(TCP)、`47998/47999/48000`(UDP)，与《通信协议》§10 映射表一致；兼容层关闭时不得开放这些端口（P7 最小暴露面）。
- 首启引导顺序：WGC 屏幕录制授权 → ViGEmBus 驱动检查 → 防火墙/专用网络标记 → 虚拟声卡（可选）。

### 1.7 已知限制

- **eGPU / 混合显卡黑屏**：Optimus 笔记本上 DXGI Duplication 可能抓到核显空帧；用 `DXGIDeclareAdapterRemovalSupport` 并在 `EnumAdapters` 时按 `DXGI_ADAPTER_DESC.VendorId` 锁定独显，WGC 不受影响。
- **UAC 安全桌面**：提权窗口在 WGC 下呈黑屏，必须让 Hermitix 同完整性级别运行。
- **HDR 协商失败**：部分显示器 `AdvancedColorInfo` 返回 `Unsupported`，需回退 SDR 并在 UI 提示（P4）。
- **MSIX 沙箱**：传统 ViGEmBus 驱动安装需 NSIS 版本；MSIX 内无法写 `C:\Program Files`，配置落在 `%LOCALAPPDATA%\Hermitix`。

### 1.8 平台验收清单

- [ ] WGC 授权弹窗一次，二次启动免重复授权；游标准确性 `IsCursorCaptureEnabled`。
- [ ] 1080p60 / 4K60 H.264 与 HEVC 各编码路径硬解正常，`libx264` 回退可用。
- [ ] HDR10 捕获 → 编码 → 播放端到端 `Static Metadata` 一致（P4）。
- [ ] SendInput 对管理员窗口可用（提权路径验证）；ViGEmBus 手柄被 XInput 游戏识别（P5）。
- [ ] WASAPI 5.1 回环声道数正确，唇音同步偏差 < 80 ms（P3）。
- [ ] 防火墙规则与专用网络标记正确，局域网另一设备可发现（P7）。
- [ ] eGPU / Optimus 机型不黑屏；MSIX 与 NSIS 两条安装路径均可升级。

---

## 2. Linux

### 2.1 UI 方案

GTK4 原生平台，libadwaita 完整支持；遵守 GNOME HIG。X11 与 Wayland 会话通过 `XDG_SESSION_TYPE` 区分，启动时选择对应捕获后端。

### 2.2 捕获 API

- **Wayland**：优先 `xdg-desktop-portal` 的 `org.freedesktop.portal.ScreenCast`（通过 `libportal` 的 `XdpPortal::screencast()`），D-Bus 调 `org.freedesktop.portal.ScreenCast.CreateSession` → `SelectSources` → `Start`，拿到 `pipewire` fd 后经 `libpipewire` 读帧。输入注入配套 `org.freedesktop.portal.RemoteDesktop`（`NotifyKeyboard`/`NotifyPointer`/`NotifyButton`），需用户在 portal 弹窗勾选键盘鼠标权限。
- **wlroots 合成器**：`zwlr_screencopy_v1` Wayland protocol 直连（Sway/Hyprland），延迟更低。
- **X11**：`XDamage` + `XComposite` 抓 `XGetImage()`，或 `x11grab`（FFmpeg）做全屏。
- **DRM/KMS 直抓（Headless）**：`libdrm` 的 `drmModeSetCrtc`/`drmModeMapDumbBuffer` 读帧缓冲，用于无显示器主机（P6 的 headless 场景）；需要 `/dev/dri/card*` 的 render/video 组权限。

### 2.3 编码 / 解码 API

- VA-API：`ffmpeg -vaapi_device /dev/dri/renderD128 -hwaccel vaapi -i ... -vf 'format=nv12,hwupload' -c:v h264_vaapi`（`libva` + `intel-media-va-driver`）。注意 **驱动版本**（P10）：`iHD`（`intel-media-va-driver`）≥ 22.4 才稳定支持 AV1/HEVC 编码，老版本需 `intel-media-va-driver-non-free`；AMD 用 `mesa-vdpau`/`libva-mesa-driver`；Intel 老核显用 `i965` driver。
- NVIDIA：`h264_nvenc`/`hevc_nvenc` + `nvidia-drm` modeset（Wayland 下须 `nvidia-drm.modeset=1` 内核参数）。
- ARM SBC（树莓派等）：V4L2 M2M `h264_v4l2m2m`，或 Vulkan Video `VK_KHR_video_encode_queue`。
- 解码：VA-API / NVDEC / `libv4l2`；渲染走 `GtkGLArea` + EGL `dma_buf` 导入。HDR（P4）经 `VAImage` 的 `VA_COLOR_SPACE_BT2020` + 10bit surface 传递。

### 2.4 输入注入权限

- X11：`XTestFakeKeyEvent()`/`XTestFakeMotionEvent()`（`libxtst`），无需特殊权限但无法注入到 `XGrabKeyboard` 的窗口。
- Wayland：只能通过 RemoteDesktop portal（合成器授权），**没有** XTest 等价物；`uinput`（`/dev/uinput`）可作为内核级兜底（P5），需 `CAP_SYS_ADMIN` 或 udev 规则 `SUBSYSTEM=="input", GROUP="input", MODE="0660"` 并把用户加入 `input` 组。虚拟手柄用 `uinput` 创建 `EV_ABS`/`EV_KEY` 设备（P5），被 Steam/SDL 识别为手柄。

### 2.5 音频

PulseAudio：`pactl load-module module-null-sink sink_name=hermitix`，用 `parec -d hermitix.monitor` 或 `libpulse` 的 `pa_stream` 采集回环；5.1 用 `module-remap-sink` 保留 `map=front-left,front-right,front-center,lfe,rear-left,rear-right`（P3）。PipeWire 用 `pw-record --target <sink>.monitor` 或 `libpipewire` 的 `pw_stream`，配合 `tee` sink 同时本地播放+采集。

### 2.6 打包与安装权限引导

- **Flatpak**：`flatpak-builder` manifest 需 `--socket=wayland --socket=fallback-x11 --device=dri --talk-name=org.freedesktop.portal.ScreenCast --talk-name=org.freedesktop.portal.RemoteDesktop`；权限引导页说明「首次需授权屏幕录制」。
- **AppImage / deb / rpm**：原生包可做 DRM/KMS 直抓与 uinput；deb 用 `dpkg-buildpackage`，rpm 用 `rpmbuild`，安装后 `usermod -aG input,video $USER`。
- 首启检测：`XDG_SESSION_TYPE`、portal 是否可用、`/dev/dri/renderD128` 是否存在、`vainfo` 输出编码 profile。

### 2.7 已知限制

- **Flatpak 不支持 KMS/DRM master**：沙箱无法取得 DRM master 权限，headless 直抓与 uinput 在 Flatpak 内不可用，必须分发原生包（P6）。
- **Wayland portal 依赖合成器**：GNOME/KDE 支持完善，部分 wlroots 合成器缺 RemoteDesktop，输入注入退化；需提示切换 X11 会话。
- **X11 下 NVIDIA 捕获**：`nvidia-drm` 未开启 modeset 时 `XGetImage` 可能拿到黑帧。
- **intel-media-va-driver 版本坑（P10）**：老驱动 HEVC 编码产生花屏，必须在启动自检 `vainfo` 并提示升级。

### 2.8 平台验收清单

- [ ] GNOME（Wayland）与 KDE（Wayland）portal 授权流程各通过一次；X11 无 portal 回退可用。
- [ ] VA-API H.264/HEVC 硬编 + 软编回退；`vainfo` 自检对老驱动给出升级提示（P10）。
- [ ] Headless DRM 直抓在原生包可用，Flatpak 内给出明确禁用说明（P6）。
- [ ] uinput 虚拟手柄被 Steam/SDL 识别；Wayland 注入失败时提示切 X11（P5）。
- [ ] PulseAudio/PipeWire 5.1 回环声道正确（P3）。
- [ ] deb/rpm/Flatpak/AppImage 四种包均能启动；局域网发现正常（P7）。

---

