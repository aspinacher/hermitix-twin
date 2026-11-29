# Hermitix Twin

> 一个应用，两副面孔：既是 Sunshine 式的串流服务端，也是 Moonlight 式的串流客户端。

Hermitix Twin 把「被串流」和「串流别人」合并进同一个应用。用户不再需要分别安装 Sunshine 和 Moonlight：同一份代码、同一个设备身份，按场景切换 Host（串流服务端）与 Client（串流客户端）角色，两台设备之间直接互联。

## 定位要点

- **单体双角色**：一个应用同时具备捕获编码与解码渲染能力，可同时运行 Host 与 Client，形成点对点互联。
- **全平台覆盖**：Windows、Linux、macOS、FreeBSD、Android、Android TV、鸿蒙、iOS、iPadOS。
- **Rust 核心**：协议、传输、加密、会话状态机用 Rust 实现，内存安全且便于跨平台复用。
- **GTK4 桌面体验**：桌面端以 GTK4 + libadwaita 为主 UI；移动端与鸿蒙因系统限制采用原生壳，绑定同一套 Rust 核心。
- **隐私优先**：局域网优先、端到端加密、基于配对的设备信任，不依赖中心账号。

## 核心场景

1. 客厅 TV / 平板串流 PC 游戏，手机作为备用控制端。
2. 外出时用手机或平板远程控制自己的电脑。
3. 两台电脑互为 Host 与 Client，任意方向串流，无需安装两套软件。
4. 无显示器主机通过虚拟显示器提供 headless 串流。

## 平台策略摘要

| 平台 | UI 方案 | 角色 | 关键约束 |
| --- | --- | --- | --- |
| Windows / Linux / macOS / FreeBSD | GTK4 + libadwaita | Host + Client | 捕获与硬件编码 API 碎片化 |
| Android / Android TV | 原生壳优先，GTK4 Android 后端中期评估 | Host + Client | MediaProjection 授权、TV 遥控器焦点 |
| 鸿蒙 | ArkUI + NAPI 绑定 Rust core | Client 优先 | 不支持 GTK，系统捕获 API 受限 |
| iOS / iPadOS | SwiftUI + UniFFI 绑定 Rust core | Client | GTK4 无 iOS 后端，App Store 审核 |

## 技术栈

Rust 2024 · GTK4 / libadwaita · QUIC (quinn) + UDP · protobuf · X25519 + AES-GCM / ChaCha20-Poly1305 · FFmpeg 与平台媒体 API · mDNS / DNS-SD。

## 文档

完整方案按八个分册组织，目录与文件均为中文命名。建议从 [方案总览](docs/总体纲要/方案总览.md) 开始阅读。

| 分册 | 内容 | 入口 |
| --- | --- | --- |
| 总体纲要 | 方案索引、项目定位与边界、关键决策清单 | [方案总览](docs/总体纲要/方案总览.md) |
| 需求细化 | 用户场景用例、功能点清单、非功能需求 | [功能点清单](docs/需求细化/功能点清单.md) |
| 系统架构 | 分层架构、模块接口、端到端流程 | [总体架构](docs/系统架构/总体架构.md) |
| 协议安全 | 通信协议、配对加密、数据模型 | [通信协议](docs/协议安全/通信协议.md) |
| 核心能力 | 主机端、客户端、输入与媒体 | [主机端设计](docs/核心能力/主机端设计.md) |
| 平台适配 | 桌面系统、移动系统、大屏与鸿蒙 | [桌面系统](docs/平台适配/桌面系统.md) |
| 界面体验 | 信息架构、交互设计 | [信息架构](docs/界面体验/信息架构.md) |
| 研发实施 | 工程规范、测试质量、构建发布、里程碑 | [里程碑](docs/研发实施/里程碑.md) |

方案以联网核实的家庭串流痛点（P1–P12）为输入，逐条映射到可研发的功能点。

## 可运行原型（研发中）

设计已落地为首个可玩闭环原型，采用已确认的三项决策：**自有协议优先 / Apache-2.0 / 可玩原型优先**。

- 技术路径：屏幕捕获 → H.264/JPEG 编码 → AEAD 加密 → UDP 分片传输 → 接收重组解密 → GTK4 画面显示 → 输入回传注入，同机即可演示。
- **单端口 48010**：握手 / 视频 / 输入复用同一个 UDP 端口，数据报按 magic + stream 字节分流（对齐设计裁决的单端口语义，QUIC 落地前由 UDP 承载）。
- 局域网自动发现：Host 广播 `_hermitix-host._tcp.local`，Client 通过 mDNS 自动列出可连接设备（无需手输 IP）。
- Crate：`hermitix-core`（共享模型/错误/配置）、`hermitix-crypto`（X25519/HKDF/AEAD）、`hermitix-session`（握手状态机 + 信任库）、`hermitix-capture`、`hermitix-media`（MF H.264 编解码 / JPEG 回退）、`hermitix-transport`（含 `secure` 加密传输与单端口分流）、`hermitix-discovery`（mDNS）、`hermitix-input`、`hermitix-twin`（GTK4 桌面应用，可执行文件 `hermitix-twin.exe`）。

运行方式（Windows 用 Git Bash）：

```bash
cargo run -p hermitix-twin --release   # 启动桌面应用（可执行文件 hermitix-twin.exe）
./scripts/test.sh                     # 运行传输回环与配置测试
```

界面为**角色首屏**（v0.2.0 交互重设计）：两张大卡「我要投屏（主机）/我要观看（客户端）」即点即动。
- **主机**：点击立即开启共享——绑定 48010 + mDNS 广播（进程内 mdns-sd）+ 自动生成 6 位配对码大字展示 + 本机画面预览；客户端连接后顶栏显示「推流中 · 已连接设备名」，键鼠操作实时注入本机。
- **客户端**：自动发现局域网主机（列表固定含「本机回环」用于同机测试，也可手动输 IP）→ 输入主机大字展示的 6 位配对码 → 连接观看。PIN 不一致在**握手期即被拒绝**（HXP1 校验往返），不再黑屏等待。
- **☰ 菜单**：设置（设备名、CPU/GPU 采集与显卡选择、捕获显示器选择、分辨率、帧率、画质、H.264 码率、客户端按键映射、音频、自动发现、单实例、关闭最小化、起播缓冲）、诊断、关于、退出。视频设置与音频起播缓冲保存后在活动会话内应用并持久化；单实例开关在下次启动时生效。
- 顶栏实时状态：就绪 / 主机·等待连接 / 主机·推流中(设备名) / 客户端·观看中。
- v0.2.7 传输与设置完善：UDP 收发缓冲扩大到 4 MiB，视频分片按批短暂 pacing，接收端支持最多 8 个相邻帧的有界重组并防止旧帧倒序输出；mDNS 显式处理服务移除，普通记录 30 秒无刷新才过期。新增 DXGI 显卡枚举/选择、完整视频设置快照热更新、77 个规范键名映射、单标题栏、关闭最小化与菜单真正退出。H.264 帧率/码率/Level 按配置协商，非 16 对齐尺寸按编码尺寸解码并裁回可见区域，SPS 尺寸变化时恢复解码器。CPU 采集与图像转换始终是 GPU 初始化、持续产帧或编码失败后的可靠兜底。
- v0.2.6 UI 投递根因修复：运行时同步线程原先调用异步 `send()` 并立即丢弃 Future，导致 PIN、状态、阶段和视频帧均未送达 UI；现全部改为 `send_blocking()`。新增真实 Runtime 主机/客户端闭环测试，直接断言两侧收到非全黑、BGRA 长度正确的 `UiMessage::Frame`。
- v0.2.5 采集/编码热修：默认使用主动抓屏的 CPU 兼容路径（当时由 `HT_GPU=1` 实验启用 GPU，v0.2.7 起改由设置页选择），GPU 连续 2 秒无产出自动回退；H.264 编码失败或启动后连续 2 秒空输出自动切换 JPEG；主机等待连接时即显示真实桌面快照；客户端 10 秒无首帧或播放中断 12 秒会退出等待并显示原因。静止桌面不再依赖鼠标微移产帧。
- 画面区域采集鼠标移动/左中右键/滚轮，窗口级采集键盘，均经加密通道回传由 Host 注入系统。v0.2.4 增加 2s 加密 Keepalive 与主机 8s 对端超时：客户端断开后主机回收会话并等待下一个客户端，无需重启共享；旧会话密文和其他来源的数据包不能给会话续期。观看中断线后的自动重连已实现（已观看会话断线后 1s→8s 退避自动重连，配对码/指纹等确定性错误与手动断开不重连）。

> M1.1 已落地：X25519 握手 + **6 位 PIN 知识因子**（PIN 参与 HKDF 派生，HXP1 VERIFY 校验往返使错误 PIN 在握手期即被拒绝）+ HKDF-SHA256 域分隔 + AES-256-GCM（附 ChaCha20-Poly1305 回退）全链路加密。**TOFU 信任库**记录对端公钥指纹，重连时校验，公钥变更即拒绝（防中间人）。**输入回传**：与视频共用同一会话密钥与同一端口。
> M2-T01 已落地：**单端口 48010 分流**（`stream_kind` 按 magic+stream 字节路由握手/视频/输入）、发送器 `shared`/接收器 `detached`+`feed_packet` 单端口 API、键盘/滚轮/全鼠标按键回传；握手来源地址即视频目标，Client 优先绑 48010、被占用自动回退临时端口。
> M2-T02 已落地：**Windows Media Foundation H.264 硬件/软件编解码**（`hermitix-media` crate：MFTEnumEx 枚举 H.264 编码器硬件优先、跳过异步 MFT、NV12 转换、Annex-B 输出；SPS 解析帧尺寸驱动 MF 解码器类型协商；解码出 BGRA8 直送 gdk MemoryTexture）。JPEG（image 软编）保留为回退。MF 编解码绕环验证通过（1280x720×60 帧，编码器真实码流 ffmpeg 可独立解码；MS 解码器深度缓冲 ~30 帧后 1:1 产出）。
> M2-T05 已落地：**音频管线**（`hermitix-audio` crate：WASAPI loopback 采集系统混音 → 48kHz 立体声 i16/10ms 定长帧 → 与视频同端口加密传输（stream=2，AAD 域分隔）→ Client 抖动缓冲（3 帧预填充/40 帧容量/欠载补静音）→ WASAPI 渲染播放）。UI 提供音频开关与实时音量滑块；**回环演示默认关音频**（同机采集→播放会啸叫）。`hermitix-audio` 16 单测 + WASAPI 真实回环示例通过（440Hz 正弦经 loopback 捕获，Goertzel 能量吻合理论值）。
> 仍属原型：无 QUIC（UDP 承载单端口语义）、PIN 为简化版知识因子而非 SPAKE2；RGB↔NV12 为标量转换（性能债，M2-T08 优化）；每帧强制关键帧（GOP 优化留待性能基线）；音频仅 Windows（WASAPI），其他平台返回 Media 错误。

## 当前状态

PC 端可玩闭环与可选安装位置的 MSI 已交付。当前验收制品为 v0.2.8：Windows 绿色便携版 `dist/hermitix-twin-v0.2.8-win64-portable.zip`（15,950,959 bytes，SHA-256 `ddbf391a29f36ada577584695fb43b3129d551e3cf2dbd608aa4da4395c1c925`，根目录 `hermitix-twin-0.2.8-win64/`，含 34 个 GTK/DLL 运行时闭包）与 per-user MSI `dist/hermitix-twin-v0.2.8-x64.msi`（12.4 MB，Manufacturer `aspinacher (一颗菠菜)`，Codepage UTF-8）。v0.2.8 新增：Windows 单窗口修复（`windows_subsystem` + logsink 内存日志面板）、**观看中断线自动重连**（1s→8s 退避，确定性错误/手动断开不重连）、**多显示器捕获选择**（设置页下拉，CPU/DXGI 输出索引贯通，GPU 失败回退 CPU 仍按所选显示器）。全 workspace 130/130 测试通过。**尚未上传 Gitee Release**（需 GITEE_TOKEN 或按 `dist/releases/v0.2.8.md` 手工上传）；物理双机 GTK 页面、Tier1 D3D-aware 实体 GPU 通路、远端按键注入仍须按《UI验收清单》人工验收。
