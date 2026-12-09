# 桌面系统适配（Windows / Linux / macOS / FreeBSD） · 卷二-macOS与跨平台

> 自 `桌面系统.md` 按规则 22 拆出。母文件为索引。

## 4. FreeBSD

### 4.1 UI 方案

GTK4 官方支持 X11 backend；Wayland 在 FreeBSD 上仍属实验（`seatd`/`wlroots` 可跑但缺 portal 生态），默认按 X11 会话设计。主题遵循 FreeBSD 的 `xdg-desktop-portal` 可选安装。

### 4.2 捕获 API

X11 用 `XDamage` + `XComposite` + `XGetImage()`（同 Linux X11 路径），依赖 `xorg` 与 `libX11`/`libXext`/`libXdamage`。DRM/KMS 直抓依赖 `graphics/drm-kmod`（Intel/AMD）与 `/dev/dri/*`，FreeBSD 13+ 通过 `drm-kmod` 提供 render 节点；NVIDIA 用官方驱动但 VA-API 支持有限。无 ScreenCaptureKit/WGC 等价 API。

### 4.3 编码 / 解码 API

- VA-API：`multimedia/libva` + `multimedia/libva-intel-driver` 或 `libva-mesa-driver`，`ffmpeg` 的 `h264_vaapi`（需 `multimedia/ffmpeg` 编译 `vaapi`）。硬件支持弱于 Linux，Intel 老驱动以 `i965` 为主。
- 软件回退：`libx264`（`multimedia/x264`），在 ARM/RISC-V 或 GPU 不可用时默认。
- 解码：VA-API/NVDEC 有限，必要时 `libvpx`/`libavcodec` 软解。HDR（P4）在 FreeBSD 上多回退 SDR，需在 UI 明确「HDR 透传暂不支持」。

### 4.4 输入注入权限

X11 走 `XTest`（`libxtst`）。内核级 evdev：FreeBSD 13+ 提供 `evdev` 支持，`sysctl kern.evdev.enable=1`，访问 `/dev/input/*` 需 `devfs.rules` 赋权（`add path 'input/*' mode 0660 group input`）。虚拟手柄（P5）用 `libevdev` 创建 `uinput` 等价设备支持不完整，优先依赖 XTest + Steam Input 键盘映射。

### 4.5 音频

OSS 原生：`/dev/dsp`（`sndio` 或 `oss`），用 `liboss` 采集；PulseAudio/PipeWire 可通过 ports 安装，回环采集同 Linux（`module-null-sink`）。5.1（P3）依赖声卡 `channel_mask`，OSS 多声道用 `SNDCFG` 或 `audio/pulseaudio` remap。

### 4.6 打包与安装权限引导

- **pkg / ports**：加入 `multimedia/hermitix-twin` port，`pkg install hermitix-twin`；用 `poudriere` 批量构建。
- 安装后引导：`pw groupmod video -m $USER`、`pw groupmod input -m $USER`（首次需 root），并 `sysrc kld_list+=i915kms`/`amdgpu`（DRM 驱动加载）。`sysctl kern.evdev.enable=1` 写入 `/etc/sysctl.conf`。
- 首启自检：X11 会话、`/dev/dri/renderD128`、VA-API driver、OSS/PulseAudio 后端。

### 4.7 已知限制

- **GPU / 驱动碎片（P10）**：VA-API 硬编仅部分 Intel/AMD 可用，NVENC 无官方支持，普遍回退软件编码，4K60 软编吃满 CPU。
- **Wayland 实验性**：无 xdg-desktop-portal 稳定支持，输入注入与屏幕录制不可用，建议 X11。
- **无 HDR 透传（P4）**：端到端 HDR 暂不支持，协商时降级 SDR。
- **虚拟手柄受限（P5）**：evdev uinput 不完整，手柄体验依赖 Steam Input。

### 4.8 平台验收清单

- [ ] X11 会话下 XDamage 捕获正常；DRM/KMS 直抓在受支持 GPU 可用。
- [ ] VA-API 可用时硬编，否则软件 `libx264` 回退稳定（P10）。
- [ ] XTest 输入注入可用；evdev 需 group 权限说明完整（P5）。
- [ ] OSS/PulseAudio 双后端音频采集，声道数正确（P3）。
- [ ] `pkg install` 与 ports 构建通过；首启 group/sysctl 引导清晰。
- [ ] HDR 协商降级 SDR 有明确提示（P4）；局域网发现正常（P7）。

---

## 5. 跨平台痛点映射小结

| 痛点 | Windows | Linux | macOS | FreeBSD |
| --- | --- | --- | --- | --- |
| P3 5.1/HDR 游戏模式 | WASAPI 5.1 + WGC HDR | PulseAudio 5.1 + VA-API 10bit | BlackHole 16ch + SCK EDR | OSS remap，HDR 降级 |
| P4 分辨率/HDR 协商 | AdvancedColorInfo + HEVC Main10 | VA-API 10bit + EDID 解析 | SCK colorSpace HDR10 | EDID 解析，降级 SDR |
| P5 手柄驱动 | ViGEmBus（XInput） | uinput 虚拟手柄 | Game Controller/Steam Input | XTest + Steam Input |
| P6 权限与休眠 | UIPI 提权 + 唤醒锁 | udev/input 组 + portal 授权 | TCC 授权 + `caffeinate` | devfs/devd 组权限 |
| P7 公网 | 防火墙规则 + 配对（见协议安全） | firewalld/ufw + STUN/TURN | 应用防火墙 + 配对 | pf 规则 + 配对 |
| P10 驱动兼容 | DXGI 适配器选择 +驱动签名 | vainfo 自检 + 驱动版本提示 | TCC 重置引导 | VA-API 回退软件 |

> 公网直连（P7）的 NAT 穿透、中继与端到端加密细节见《协议安全》分册；本文仅覆盖平台侧端口、防火墙与权限引导。休眠/唤醒锁（P6）在各平台通过 `SetThreadExecutionState`（Win）、`systemd-inhibit`（Linux）、`caffeinate`（macOS）、`devd` 唤醒钩子（FreeBSD）实现，由 `hermitix-platform` 的 `PowerManager` trait 统一封装。
