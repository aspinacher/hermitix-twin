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
- **客户端**：自动发现局域网内的主机（mDNS，无需任何手动配置；同机测试可用 debug 构建或设 `HT_SHOW_LOOPBACK=1` 显示「本机回环」条目）→ 选中主机后输入其大字展示的 6 位配对码 → 连接观看。PIN 不一致在**握手期即被拒绝**（HXP1 校验往返），不再黑屏等待。
- **☰ 菜单**：设置（**自动更新分区置顶**：当前版本/最新版本/上次检查、检查周期、自动下载、「立即检查更新」；以及设备名、CPU/GPU 采集与显卡选择、捕获显示器选择、分辨率、帧率、画质、H.264 码率、客户端按键映射、音频、自动发现、单实例、**关闭按钮最小化与通知区域（托盘）开关**、起播缓冲）、**显示/隐藏日志区域**（底部日志区默认完全隐藏，打开后可拖分隔条调高度）、**检查更新…**（打开设置即查一次，下载/应用按钮按结果自动出现）、诊断、关于、退出。视频设置与音频起播缓冲保存后在活动会话内应用并持久化；单实例开关在下次启动时生效。
- **关闭按钮**：默认最小化到**任务栏通知区域托盘小图标**（左键/双击/右键菜单恢复；「退出」真正退出）；关掉托盘开关后退化普通最小化到任务栏。运行环境（本地控制台 / RDP / 锁屏安全桌面）在开启共享时自检并显示，GPU 环境性失败自动 CPU 兜底并在恢复后自动切回。
- 顶栏实时状态：就绪 / 主机·等待连接 / 主机·推流中(设备名) / 客户端·观看中。
- v0.2.9 更新入口可发现性修复：用户此前在主界面找不到更新操作按钮与配置项（更新分区埋在设置弹窗最底部，默认窗口高度一屏放不下）；现将「自动更新」分区移到设置弹窗顶部，并在 ☰ 菜单新增「检查更新…」入口（打开设置并立即触发一次检查）。
- v0.2.9 日志面板可调高度：底部状态栏与日志面板改为分隔面板（GtkPaned），拖动中间分隔条即可手工调整日志面板高度（180–640px 钳制，加宽 sash 便于抓取）；折叠态直接向下拖开即展开，展开高度持久化到配置（停顿 800ms 后落盘，防拖动中频繁写盘），下次展开按上次拖出的高度恢复；窗口拉伸时内容区吃增量、日志面板保持用户选定高度。
- v0.3.1 日志区域完全隐藏（用户反馈「默认折叠在下面还能看到」不可接受）：☰ 菜单新增「显示/隐藏日志区域」开关，关闭态底部**完全隐藏**、不再留状态栏残条；打开态保留分隔条拖拽调高度（180–640px）与持久化；同时修复启动时 Gtk-WARNING（空前景色标签）与 Paned 分配过小把底部挤没的隐患。
- v0.3.2 三项现场修复（用户实测反馈，接续 v0.3.1 纯色问题排查）：
  1. **C 盘禁写路径治理**（用户裁决「不应该有文件输出到 C 盘，日志等临时输出应该只在自己的目录下」）：新增 `hermitix_core::paths` 唯一路径总闸——配置/信任库/滚动日志/更新暂存/备份/更新历史/托盘图标临时文件全部收敛到**应用自身目录**（exe 同级 `tmp/ logs/ backup/ config.json` 等；`HERMITIX_DATA_DIR` 环境变量可覆盖；目录不可写时降级「不落盘」——绝不回退任何 C 盘路径）；旧 `~/.config/hermitix-twin/` 与 `%LOCALAPPDATA%/HermitixTwin/` 文件一次性**复制**迁移（不删旧文件，清理与否用户自定）。
  2. **GPU 捕获命中虚拟显示适配器致纯色**（v0.3.1 修复后「本机预览也是纯色」的续因）：现场定位——本机装有向日葵/AweSun 的 IDD 虚拟显示驱动，显卡选择命中虚拟适配器时 DXGI 帧**正常到达但全是纯色且不报错**。修复：适配器枚举标注「是否带桌面输出 / 是否主屏所属」；`gpu_adapter_plan` 裁决——所选显卡无桌面输出（或已不存在）时**自动改走主屏显卡并在状态栏播报原因**，初始化硬失败则按序改试其他适配器，全部失败才回退 CPU；设置页显卡下拉标注「无桌面输出（不可用于桌面复制）／显存 0（疑似虚拟显示驱动）」并默认选主屏所属适配器。
  3. **GPU 路径周期性纯色质检 + UI 消息泵帧合并**：Tier1 零 CPU 设计做不了逐帧校验——改为每 2s 借一帧 staging 只读采样，连续 2s 纯色即告警（与 CPU 路径对称，画面照常推流）；UI 消息泵对多 MB 级的视频帧消息做「每批只保留最新一帧」合并，消除观看态（60fps×数 MB/帧）无界队列积压——用户主机因内存不足重启事故的内存治理项。
- v0.3.3 确保选中正确 GPU（用户反馈「还是纯色」后的第三轮根治）：v0.3.2 拦不住**激活态的 IDD 虚拟显示驱动**——它也有 AttachedToDesktop 桌面输出（本机实证：向日葵远控会话建立时 IDD 适配器才出现，平时枚举不到）。v0.3.3 从「启发式规避」升级为**证据驱动的三层闭环**：
  1. **名称识别**：适配器名称命中虚拟显示驱动特征（IDD/IddBox/Oray/ToDesk/Parsec/spacedesk/usbmmidd 等）→ `gpu_adapter_plan` 判为不可信，即使有桌面输出也让位真实显卡；设置页下拉标注「疑似虚拟显示驱动（桌面复制会出纯色，不可选）」，默认项跳过虚拟嫌疑适配器（真实双显卡场景用户选独显仍保留）；
  2. **启动试采验证**：每个候选适配器组装管线后先即时试采 ≤6 帧（约 0.6s 封顶）——全纯色即**验证失败**直接改试下一候选，静止桌面（无帧）中性放行不误杀；本会话内失败的适配器进**禁选表**，不再重复尝试；
  3. **运行期自动改选**：每 2s 周期质检发现连续纯色 ≥8s 且仍有未试候选 → 禁选当前适配器、自动切下一候选并播报；全部候选已试过则维持告警不再震荡。
  另：本机预览（等待连接阶段的桌面快照，走 CPU/GDI 路径）为纯色时即时说明原因——采集正常但当前桌面不输出真实内容（远控会话/锁屏/UAC），附当前会话环境，不再让用户对纯色预览误判为应用故障；主机两条捕获路径启动状态行均附「会话环境」便于现场自证诊断。
- v0.3.4 Tier2 视频转换链根因修复（v0.3.3 交付后用户两轮报障「还是纯色」「本机的预览画面也是纯色」的实锤根因）：GPU 转换器 `GpuConverter` 给 VideoProcessor 的**源矩形是 `RECT{0,0,0,0}`**——D3D11 语义里这是**空矩形**（right<=left），VideoProcessorBlt 对视频流一个像素都不渲染，输出整帧被 VP 背景色填充（整数常量，实测经 NV12→BGRA 回读的平均值恒 216.5）。Tier2 编码链（VP→NV12→MF H.264）与本机预览（NV12→BGRA）喂的都是这些常量帧 → **客户端纯色 + 本机预览纯色**，而 DXGI 原始桌面帧完全正常——三大症状一个根因，也解释了 v0.3.3 主机日志「采集健康、零告警」与画面对不上的怪象。修复与加固：
  1. `gpu.rs` 新增纯函数 `full_source_rect(in_w,in_h)` 并把 `convert()` 的源矩形改为全输入（`convert()` 每帧按真实桌面尺寸显式 SetStreamSourceRect）；补 3 个防回归单测（全图覆盖/永不为空/事故形状存档），锁死空矩形不再回归；
  2. **纯色质检失明修复**：运行期 2s 周期质检原先只读**原始 BGRA 桌面纹理**，对中间层（VP→NV12）纯色完全失明；现改为**双链采样**——内容链（VP 输出 NV12 回读→BGRA）为权威判据，原始 BGRA 顺带采样归因：内容纯色 + 原始真实 → 告警文案明确指向「GPU 转换链（VideoProcessor→NV12）输出纯色——转换器异常」，桌面本身纯色 → 维持原告警；
  3. 现场取证工具固化为 `crates/hermitix-capture/examples/pure_probe.rs`：逐适配器跑 DXGI 8 帧 / GDI 8 帧 / Tier2 复刻探针（桌面纹理→GpuConverter→NV12 回读→BGRA），输出 `U/k` 判决 + 均值，可直接复现「src 真实 vs t2 全 U」的链级割裂。
  本机验证：修复前 TIER2 探针 `src:kkkkkkkk / t2:UUUUUUUU`（均值恒 216.5），修复后 `src:kkkkkkkk / t2:Ukkkkkkkk`；这也是**历史上第一次跑通 Tier2（VideoProcessor 真实通路）端到端正确性验证**（此前仅 Tier1 D3D-aware 挂起项）。
- v0.3.5 观看沉浸模式与更新报障修复（用户需求「需要支持全屏模式和无边框窗口模式」；「更新 404 原因排查」）：
  1. **全屏 / 无边框窗口两种沉浸模式**：观看页按情形切走窗口 chrome（HeaderBar/标题行/底部控制条）、画面贴边铺满，右上角浮动静默退出条（4s 淡出，鼠标移动重显）。**F11** 在常规↔全屏往返，**ESC** 仅在全屏态退出（无边框保留"切得出去但 ESC 不抢键"的语义），☰ 菜单提供「进入全屏/进入无边框/退出/互切」四项定向动作；离开观看页（回角色页/连接失败）自动还原常规窗口，用户用系统手势退出全屏后 chrome 同步还原；F11/沉浸态 ESC **绝不下发远端主机**（键鼠回传侧显式消费）。设置页新增「观看连接后自动进入」下拉（常规/全屏/无边框，持久化；未知配置值回落常规，不把用户困在全屏）。
  2. **更新 404 根因修复**：实证 manifest（git raw）200 正常而制品直链 404——v0.3.3/v0.3.4 的 Gitee Release 从未创建（附件上传缺 `GITEE_TOKEN`，`releases/download/<tag>/<name>` 对未创建的 Release 一律 404）。修复：HTTP 非 200 统一走 `describe_http_failure` 中文映射（404 解释"Release 尚未创建或附件未上传"并给发布页出口；403/429/5xx 各自给原因），下载前 `probe_asset` 预检直链可拉性（404 提前报而不是下到一半才失败）；设置页更新分区新增「打开发布页」按钮（交系统默认浏览器）与可复制状态行，便于手动下载与报障贴图。
  3. **☰ 菜单按钮视觉优化**：`.app-menu-btn` 三态（hover/active/checked 底色渐进 + 边框增亮）、160ms ease 过渡、38px 触达尺寸、11px 圆角；popover.menu 补 contents 内边距、modelbutton 圆角与 hover 底色、separator 细分隔线与间距；焦点环用主题命名色（规避 GTK4.24 无 `outline` 属性的兼容坑）。淡入淡出与主题色全部走 `alpha(currentColor,…)`，深浅色模式同源。
- v0.3.6 M4-B 登录引导 + 默认界面 Moonlight 化（用户需求「登录功能继续研发」+「作为服务端投屏模式应该是设置菜单里的选项，默认打开界面参考 moonlight 设计」）：
  1. **M4-A 探针接线**：`winsession::host_session_state` 把会话环境探测（远程优先于锁屏/安全桌面；非 Windows 恒 Unknown 保守引导）装进主机握手 responder，随 ACK 尾部状态字节回传；客户端 `connect_once` 改 `handshake_with_state`，拿到状态即发 `UiMessage::HostState`（断线重连重发）。旧主机 41 字节 ACK 向后兼容（=Available，不弹卡）。
  2. **M4-B 登录引导卡片**：观看页 Overlay 引导卡——主机回报 RDP 占用/锁屏安全桌面/未知时，弹出「主机桌面当前不可用」+ 一句话原因 + 三步恢复指引（恢复桌面显示/回到控制台会话/勿锁屏）；「返回主机列表」断开重连、「知道了」仅本次收起；主机恢复后收到真实帧自动收卡。文案单点映射 `guide_content` 纯函数（单测覆盖四态）。
  3. **默认界面重构（对标 Moonlight）**：移除角色首屏，双击启动直接落在「选择要观看的主机」主机库页（设备发现 + 手动 IP + 配对码 + 刷新）；「作为服务端投屏」不再是首屏二选一卡片，而是**设置菜单「投屏共享（作为主机）」开关**（会话级、不持久化，重启默认仍是观看端），客户端页头保留「作为主机投屏…」直达设置。
  4. **M4-C 凭证登录 MVP（Moonlight/Sunshine 式「凭证送主机、主机校验解锁」）**：协议新增凭证流 `STREAM_CRED=3`（Client→Host，input_key 域）与回执流 `STREAM_CRED_RESULT=4`（Host→Client，av_key 域），复用输入包格式、seq 严格递增防重放、旧版忽略新 stream 字节（向后兼容）；引导卡内新增「主机账号/主机口令」表单，「发送凭证登录」经 AEAD 通道直达主机（不落客户端盘、不进日志）；主机 `winsession::attempt_host_login` 先用 `LogonUserW` 校验账号口令，通过后 `tscon 本会话 /dest:console` 尽力把会话交还物理控制台（RDP 占用免重启恢复路径）；结果 `LoginReport`（Accepted/WrongCredential/Unsupported + 下一步人话）回传并落到引导卡状态行。锁屏/安全桌面场景口令可校验但不代为注入（Windows 权限边界，设计文档 §12 如实告知）。
- v0.3.7 向日葵式首屏整体改版（用户需求「布局设计成类似这种」——参考向日葵「远程协助」页截图，经确认取「首屏整体改版」方案）：
  1. **左侧导航 + 四页结构**：导航 ListBox（远程协助/设备/投屏·副屏/设置）+ Stack（`PAGE_RA/PAGE_DEV/PAGE_HOST/PAGE_WATCH`）；双击启动直接落在「远程协助」页（替代 v0.3.6 的 Moonlight 主机库页与更早的角色首屏）。设置行只开弹窗不切页；观看中导航拦截并提示先用「断开」结束会话。
  2. **远程协助双卡**：区一「远程协助本机」= 共享开关 + 识别码（设备名 · IP:48010）+ 6 位配对码大字 + 复制/停止（开关与设置页「投屏共享」共用同一 `host_mode` 事实源，幂等；开启共享不强行跳页，配对码与主机页同源双写）；区二「远程协助他人」= 识别码（设备名或 IP 二义解析）+ 配对码 + 连接 + 远程桌面/远程文件互斥单选（gtk4 0.11 无 RadioButton，用 CheckButton group 实现；远程文件禁用占位、tooltip 说明后续版本）+ 客户端音频 + 发现台数 + 查看设备。
  3. **设备页动线**：局域网发现列表（名称 + IP:端口）→ 点某行自动跳回远程协助页、预填识别码、tooltip 标注已选主机、焦点落配对码框；发现定时刷新/刷新按钮按设备 id 恢复选中且**不得把停留在设备页的用户弹回远程协助页**（`dev_syncing` 防重入守卫；导航选中态同理由 `nav_syncing` 守卫）。
  4. **状态同步与复位**：推流中/客户端断线等 Phase 动线保持原语义（接流切「投屏/副屏」主机页看统计，可随时导航回远程协助页且状态行同步为「已连接 xx，对方正在观看本机画面」）；停止共享（首屏/设置页两入口）同步复位远程协助区与主机页陈旧配对码/状态；连接失败落回远程协助页并给出可读原因。
- v0.4.3 设备互信机制 Phase 1（登录根因修复——「配对后不再重复校验配对码」，《docs/研发实施/设备互信机制设计.md》v1.1）：
  1. **长期设备身份（身份层）**：每安装一份 X25519 静态密钥对落盘 `identity.key`（32 字节原始私钥，与 `trust.json` 同目录同权限策略），重启不换密钥——对端指纹跨连接稳定，互信才能锚定。私钥明文落盘为已知风险（Phase 2 DPAPI/Keychain 加固），丢失/损坏按换机语义重建；`DeviceIdentity::load_or_create` 单测覆盖加载/重建/ephemeral。
  2. **互信信任库（信任层）**：`TrustLevel` 三级（Mutual 互信 / Credential 凭证 / Legacy 旧记录，serde 缺省 Legacy 保证旧 `trust.json` 直读）；库键统一为指纹本身，`TrustCheck` 收敛为 New/Trusted（原「指纹 Changed 硬失败」移除——不同公钥即不同设备 = New，必须完整 PIN 配对，30s 轮换码即冒充门禁）；`mark_mutual`/`touch_verified`/`is_mutually_trusted`/`has_mutual_named`/`untrust`；原子写盘（tmp+rename）+ 进程写锁内重读合并（修同安装双角色并发落账丢更新）。
  3. **免 PIN 快速通道（协议层）**：HELLO/ACK 尾字节 flags（bit0=TRUST_FAST_REQ/ACK）——主机按对端**长期公钥**查库确认 Mutual 才放行，客户端伪造标志无意义；信任模式走 `hxp-v1t/*` HKDF 标签组（与 PIN 路径 `hxp-v1/*` 密码学隔离，录音无法跨模式重放）；`TRUST_OK`/`TRUST_OK_ACK` AEAD 令牌往返替代 VERIFY 确认。旧主机/旧客户端按固定偏移解析、尾字节安全忽略，前后向兼容。
  4. **接线与文案（应用层）**：客户端重连自动申请快速通道（本机有同名 Mutual 记录即免 PIN，覆盖 PIN 30s 轮换与主机重启场景）；主机 accept 成功后无条件 `mark_mutual`（双向互信闭环）；设备页互信徽标（互信/凭证/旧版记录）+ Legacy 灰显「重连需配对码」；对端撤销/配对码轮换致回落失败时报 `FailKind::RePair`（🔁）「对方已取消互信或配对码已更新，请让主机重新分享配对码后重新配对」，终结无限重连。
  5. **测试**：全 workspace 208/208 通过、clippy 零警告；新增环测——异配对码主机免 PIN 重连、主机撤销互信后握手失败报「重新配对」；单进程集成测试显式分染主机/客户端长期身份（生产双机天然分离）；IT-10 改写为新状态机语义。
- v0.4.5 界面文案修订 + 纯自动发现选主（两项界面层变更，协议与核心 crate 零改动）：
  1. **界面文案修订（22 条，P0→P4 五级分类）**：全量可见文本走查修复——调试格式串与内部任务编号（`失败[{kind:?}]`、M4-B/M4-C）不再泄漏到界面；「3 次 / 30 秒」等硬编码上限改引用 `AUTH_MAX_ATTEMPTS` / `AUTH_LOCK_SECS` / `PIN_REFRESH_SECS` 常量；空闲态「就绪 — 远程协助」、音频开关「播放主机声音」等同态两口径统一；授权记录/观看页标题改显实际输入的识别码（22 条中唯一行为可见改动，纯展示层）。见《docs/研发实施/交接-UI文案修复-v0.4.4.md》。
  2. **选主流程改纯自动发现**：远程协助页移除「手动输入主机」输入行与回车站点，主机一律经 mDNS 自动发现填充；新增四态发现状态行（发现中 / 暂未发现主机 / 已发现 N 台主机 / 发现失败带原因与自动重试提示，纯函数 `ra_discovery_status` + 单测覆盖）；设备页点击行直跳远程协助页并聚焦配对码，互信未在线仅提示「等对方开启共享后将自动出现」；发现 ticker 恒开。取舍记录：跨网段主机不再可达（原手动 IP 为唯一兜底），后续补法建议为设置页高级「静态主机」而非回填表单行。见《docs/研发实施/交接-自动发现选主-v0.4.4.md》。
  3. **测试**：全 workspace 209/209 通过、clippy 零警告、release 冒烟通过。
- v0.4.2 编码效率、设备管理与视觉令牌（用户需求「设备应该支持删除」+「优化配色和字体可读性」）：
  1. **H.264 GOP 优化**：默认每帧 IDR 改为约 1 秒关键帧（此前 30%+ 码率预算耗在帧内编码）；设置页新增「关键帧间隔（GOP）」下拉（每帧 IDR / 约 1 秒（默认）/ 约 2 秒 / 约 3 秒），弱网高丢包可切回每帧 IDR 换最快恢复；协议无 IDR 请求机制，故默认只到 1 秒（丢包劣化上界约 1 秒）；旧配置 JSON 自动升级无需手动改。
  2. **设备页支持删除互信设备**：每行「删除」按钮两步确认（首点变「确认删除」、3 秒内再点生效、超时自动复位防误触）；TOFU 信任库条目与凭证授权条目均可删除，删后列表立即刷新并给状态反馈；`TrustStore::untrust` 单测覆盖。
  3. **界面视觉样式重设计（布局与交互全保留）**：`load_css()` 重组为设计令牌——主题自适应表面色 `alpha(currentColor)` 阶梯（亮/暗双主题）、五档字体阶梯（PIN 48/32 等宽 → 页标题 17(700+0.2px 字距) → 次级 15(600) → 正文·等宽 13 → 辅助 12 统一 0.70 透明度）、错误提示色双主题对比度 ≥4:1、视觉节奏统一（卡 padding 20/radius 12、行 radius 9、全局过渡 130ms）。GTK4 CSS 已知限制：不支持 `/* */` 注释与 line-height，「行距」以块间距节奏实现。
  4. **工程**：新版工具链 clippy 全仓清零（17 处手工 + 14 文件自动修复）；性能基线刷新（60 样本/场景，benches/baseline.json）；全 workspace 193/193 测试通过、零警告。
- v0.4.1 清晰度与卡顿修复（用户反馈「解决下清晰度和卡顿问题」）：
  1. **默认输出改为原生分辨率**（`stream_width` 默认 1280 → 0）：此前任何显示器都被统一降采样到 1280 宽（1080p 实际只推 1280×720），是画面糊的最大单一根因；旧配置缺省升级后自动获得原生清晰度，低带宽场景仍可在设置页显式选「1280 宽 · 等比缩放」档（或 720p/1080p/1440p/自定义）。
  2. **CPU 缩放滤镜 Nearest → Triangle（双线性）**：选降采样档时文字边缘的锯齿/闪烁显著减轻（20→30fps 预算内开销可忽略）。
  3. **默认帧率 20 → 30**：鼠标移动/滚动的跟手性提升；CPU 采集路径在 1080p 下仍有足够余量，卡顿用户可调回 15/20。
  4. **默认画质 72 → 80**：同时驱动 JPEG 回退编码与 H.264 自动码率估算（1080p 约 7.5→8.3 Mbps），静态文字更锐利。
  5. 配套：客户端发送帧前增加停机闸（停止后不再向已停 UI 通道推在途帧）、自动重连环测补积压排空消除竞态；`VideoSettings::default()` 回归单测锁定三项默认值。全 workspace 190/190 测试通过、零警告。
- v0.4.0 UI 四页重构（用户对界面结构的整体重列要求）：
  1. **四页 Stack**：远程协助 / 设备 / 设置 / 观看；主机功能收敛进远程协助页「远程协助本机」区；移除投屏副屏页与右上角 ☰ 菜单（功能并入设置页「应用与关于」：诊断/关于/沉浸三态/退出，以及「常规」：显示日志区域）。
  2. **远程协助他人改设备下拉**：在线主机 + 互信未在线 + 手动输入三态，签名防抖（3s 发现刷新不抽换开展中的下拉）；新增「刷新配对码」+ 配对码 30 秒自动轮换（主机侧热写入、下次 accept 即时生效，在途会话不受影响）。**v0.4.5 起「手动输入」项已移除**，选主改纯 mDNS 自动发现（见下「v0.4.5」条与《docs/研发实施/交接-自动发现选主-v0.4.4.md》）。
  3. **设备页改互信设备主区**：TOFU 信任库 + 登录授权记录合并展示，按最近互信排序，点击行直接连接（在线预填地址跳远程协助页聚焦配对码；未在线预填设备名提示改 IP）；次级区保留局域网在线主机。
  4. **设置页常驻独立页**：页头保存 + 「已保存」反馈，错误跨访问残留进页即清；更新分区置顶。
  5. **打磨**：互信列表信任库 mtime 缓存 + 内容签名防抖、在线主机列表签名防抖（3s 刷新不闪行/不丢焦点）、设备名空值兜底 hermitix-<pid>、设备页矮窗口整页滚动、集成测试 HT_TEST_PORT 端口钩子（48010 被占不再假绿跳过）。全 workspace 189/189 测试通过；cargo build --all-targets 零警告。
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

**v0.14.0 本地已就绪（Gitee Release id 待回填——本机令牌失效 API 401；tag v0.14.0，manifest latest=0.14.0）**：按既有方案与原型重构全项目的收口版——① **协议 §12 家庭授权**：设备页互信行新增「观看/键鼠/音频/管理」四个**独立可选开关**，默认全位（授权即可信），观看也可单独关闭，改动**不必重连**即生效，CLIPBOARD 位不暴露但保留 CLI 已设值；② **协议 §10 密钥轮换**：REKEY 载荷→控制通道请求/确认→双方各自派生同一把新密钥→纪元切换→旧钥留 60s 兜底乱序包，四个触发条件（24h / 2²⁴ 包 / epoch 跳变 / 手动）全部落地，轮换期间媒体不中断；③ **协议 §9 撤销**：墓碑黏性化、握手 REJECT、显式「解除撤销」为唯一恢复路径，只读观看者上限 4 路；④ **会话控制权**：默认单控制者 + 接管请求弹窗（5s 确认）+ 空闲 60s 自动让权，输入/音频/管理按位放行；⑤ **可观测性**：Nack 稳定错误码呈现、诊断补「互信与授权现状」。制品：zip `dist/hermitix-twin-v0.14.0-win64-portable.zip`（27,012,189 B，sha256 `45ffd55bf73f8ab4561d454ef981a7065c6178997254eef5baf728913d1bcbb9`）；MSI `dist/hermitix-twin-v0.14.0-x64.msi`（21,250,848 B，sha256 `2373a8fbfdcfa4adbec86b13669e2988ec0a4f4dcbf514422e2f52d6d8ea0eae`，ProductCode `{690061DD-5523-4BB8-848D-4A5F1BAC2E30}`）。门禁：全 workspace **0 failed**（cargo test --all-targets exit 0）；clippy 零告警；fmt 零漂移；代码文件 >800 行 0 个、文档 >15,000 B 0 个。已知边界：远程剪贴板通道/文件传输/应用启动/负载协议级上报/动态调参未实现；§9 多主机签名撤销列表未实现；主机侧主动发起轮换待补。

**v0.13.0 已上线（Gitee Release id 1411839，按策略已被 v0.14.0 取代；tag 保留，制品记录见 `dist/releases/v0.13.0.md`）**：单进程锁屏抓屏 + 引导卡单机自测按钮；**重要：RDP 连接中进程内抓屏抓的是当前 RDP 会话桌面，抓不到主机物理控制台锁屏**——实测证据见 `docs/研发实施/交接-锁屏抓屏会话隔离实证-v0.13.0.md`，方案 A/B/C 待用户裁决。制品：zip `dist/hermitix-twin-v0.13.0-win64-portable.zip`（26,748,301 B，sha256 `790e7628edd9cb8d4f30bbf54ed6b62c89a749f6bcba728597b34eb77b98042a`）；MSI `dist/hermitix-twin-v0.13.0-x64.msi`（21,054,240 B，sha256 `b08f2bc4f058fa49153bbc42a311b8725e9667751d5ac2582a10398cc07407a9`，ProductCode `{AD1B3EAF-E046-44F7-A97E-280228AB8811}`）。门禁：全 workspace **355 passed / 0 failed**；clippy 零告警。



**v0.11.0 已上线（Gitee Release id 1410352，当前唯一在线 Release；tag v0.11.0，manifest latest=0.11.0）**：两件正事——① **「复制」显示模式**（R6 P2 收官：设置页新增档位；主机恒推主屏 + FrameMeta mirror 标记，客户端画面铺满、输入坐标映射同步切换；退出/断线还原等比显示）；② **凭证登录「交还控制台」报障修复**（根因：非管理员进程执行 tscon 恒被拒——直连失败自动提权重试，主机屏幕一次 UAC、允许后交还控制台）。附**工具链切换**：WinGet gvsbuild GTK 包损坏（幽灵目录 + GitHub 下载阻断）→ 改用 MSYS2 ucrt64 同源 GTK4 4.24.2（构建脚本已加候选链；MSI 链自动跟随）。

验证：全 workspace **381 passed / 0 failed / 2 ignored**（新增 5 单测）；clippy 零告警；新代码 rustfmt 零漂移。制品：`dist/hermitix-twin-v0.11.0-win64-portable.zip`（26,518,194 字节，sha256 `70af452105fab5a5e9d35a72e0b71dcd38800f5c8b0e7aeaccdc202eb0f8570b`）+`dist/hermitix-twin-v0.11.0-x64.msi`（20,841,248 字节，sha256 `b0a937263f3964e2ae41e1d82c6383b511e8e6b6589159f5c84e27a530134eee`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {42C8A90F-FEBA-4108-AAF4-A23E695208ED} 存证 packaging/windows/product_code.txt），zip + MSI 双附件匿名下载复核 sha 均与本地一致；manifest latest=0.11.0。按「只保留最新版制品」策略，v0.10.1 Release（id 1409788）已移除（tag 保留）。已知限制：复制模式三态与 UAC 授权链路待真人（批次 ⑳）；MSYS2 bundle 实机启动冒烟待补（缺 VC 运行时分发 DLL 与 immodules 的取舍见交接文档）。

**v0.10.1 已上线（Gitee Release id 1409788，按策略已被 v0.11.0 取代：tag 保留，制品记录见 dist/releases/v0.10.1.md）**：**配对码更新时间可配置**——主机共享时配对码的自动轮换周期从编译期常量改为用户可配置，缺省维持 60 秒（历史行为不变），旧配置零迁移：
- **设置页「配对码轮换周期」五档**：15 秒 / 30 秒 / 60 秒（默认）/ 5 分钟 / **关闭自动轮换**（仅「刷新配对码」手动更换）；切换即写配置并**即时生效**——host 轮换 ticker 每 tick 现读配置，无需重启或重开共享；周期变更只影响下一次到期判定（不立刻换码、不追溯已过时间）。
- **数据与兜底**：core 新字段 `pin_refresh_secs`（serde 默认 60，旧 config.json 缺字段加载即得历史值）；`clamp_pin_refresh_secs` 归一野值（0=合法关闭档；10..=3600 秒透传；1~9 秒的「每码一换」竞速与越界值回落 60）；三处 UI 说明按当前档位生成。

验证：全 workspace **376 passed / 0 failed / 2 ignored**（新增 4 单测）；clippy 零告警。制品：`dist/hermitix-twin-v0.10.0-win64-portable.zip`（18,894,600 字节，sha256 `609c0033029f4d5f08e5b01ac114b82c97ec3159238b3521e63c19a8ad10c75d`）+`dist/hermitix-twin-v0.10.0-x64.msi`（15,028,956 字节，sha256 `6c8886b8a88597b07e367957726d916e381ac683de97f6d3894a4cbf01ed4a06`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {96741EB9-BB72-4BA5-9430-05AA6A38B511} 存证 packaging/windows/product_code.txt），zip + MSI 双附件匿名下载复核 sha 均与本地一致；manifest latest=0.10.0。按「只保留最新版制品」策略，v0.9.7 Release（id 1409409）已移除（tag 保留）。已知限制：本环境进程沙箱无法运行 GUI 子系统进程（GUI 冒烟与档位切换实机走查待真人，批次 ⑰）；沿承全部真人走查批次（⑯⑮⑭⑬⑫⑪⑩~⑦ + v0.7.1 七条 + v0.7.0 HDR 五条 + v0.8.0 五用例）。

**v0.9.7 已上线（Gitee Release id 1409409，按策略已被 v0.10.0 取代：tag 保留，制品记录见 dist/releases/v0.9.7.md）**：**登录端口链路修复**——自定义端口主机（静态主机登记的 NAT 外部端口，或手工改过 config.port 的主机）上「有画面但键鼠标失效、数秒后断、凭证登录永远等不到回执」的根因修复，协议/配置结构零变更，v0.9.6 制品可直接覆盖升级：
- **客户端输入/凭证/指令对端端口不再硬编码 48010**：旧实现把「本端首选绑定端口」（NAT 对称性用途）当作对端端口——非默认端口主机的键鼠、keepalive、凭证登录、重启指令全部发往无人监听的 48010（画面走握手端口所以正常，形成「能连上却用不了、登不上」）。修复：`session_peer_port` 纯函数（0 → 默认端口；自定义端口原样透传），会话线程与 UI 层共用；状态行显示真实端口。
- **主机监听端口改用设备宣告端口**：旧实现恒绑 48010——配了自定义端口的主机「mDNS 宣告 X 端口、实际监听 48010」，对端按宣告端口全部连不上。修复：`host_listen_port` 纯函数（默认端口时保留 HT_TEST_PORT 测试钩子，既有行为零回归）。

验证：全 workspace **372 passed / 0 failed / 2 ignored**（新增 2 单测锁死两种端口裁决）；clippy 零告警。制品：`dist/hermitix-twin-v0.9.7-win64-portable.zip`（18,887,158 字节，sha256 `835d6b66fd463411e3e1286d814db8a059cda920f24627f456a044eaa4b46472`）+`dist/hermitix-twin-v0.9.7-x64.msi`（15,037,148 字节，sha256 `6d250873b1e6e4d54c90e0a6c86084c033f9b2278bfcd3ea70c2aa9aa9e7ee95`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {461B6038-BD6C-4E4B-B39F-7C6163DBC509} 存证 packaging/windows/product_code.txt），zip + MSI 双附件匿名下载复核 sha 均与本地一致（MSI 复核首次遇 curl 35 网络瞬断、重试通过）；manifest latest=0.9.7。按「只保留最新版制品」策略，v0.9.6 Release（id 1409234）已移除（tag 保留）。已知限制：本环境进程沙箱无法运行 GUI 子系统进程（GUI 冒烟与 exe 级 e2e 待真机）；沿承全部真人走查批次（⑯⑮⑭⑬⑫⑪⑩~⑦ + v0.7.1 七条 + v0.7.0 HDR 五条 + v0.8.0 五用例）。

**v0.9.6 已上线（Gitee Release id 1409234，按策略已被 v0.9.7 取代：tag 保留，制品记录见 dist/releases/v0.9.6.md）**：**开机自启回执链路修复 + 凭证登录诚实回执收尾**——两处均属「无人值守/登录恢复链」上的真实缺陷修复，协议/配置/端口零变更，v0.9.5 制品可直接覆盖升级：
- **开机自启：开启/关闭后界面无结果（v0.9.0 起静默失效）**：提权子命令的结果文件路径由父子进程各自用本进程 pid 推导——子进程把结论写进 `autostart-result-<子pid>.txt`、父进程永远轮询 `autostart-result-<父pid>.txt`（系统侧其实已改完，父只会走到 144s 后误报「执行超时」）；且结果轮询挂在对话框临时 Label 上，对话框一销毁轮询链第一个 tick 即断。修复：结果路径改由**父进程生成并经命令行显式传给提权子进程**（build_apply_param/parse_apply_args/run_apply_command 五参协议，三处同步点有往返单测锁定）；轮询链去掉控件生命周期依赖；发起前预清陈旧结果文件；**设置页新增「开机自启」状态行**（初值按 schtasks/Winlogon 真实态，提权成功/失败/超时实时落这行）。
- **凭证登录接管回执收口**：`try_console_reattach_for` 只承诺执行器确认过的事——应用自身会话随接管恢复桌面才说「画面随后自动继续」；应用跑在服务会话（无人值守计划任务形态）或在被接管的远程会话里时如实说明；应用自己正占控制台的远程会话 → 不踢自己，如实告知（详见《docs/研发实施/交接-开机自启回执修复-v0.9.6.md》）。

验证：全 workspace **370 passed / 0 failed / 2 ignored**（新增 6 单测：父子路径一致性往返、disable 空口令放行但结果路径必填、GUI 启动不受影响、接管存亡裁决×3）；clippy 零告警。制品：`dist/hermitix-twin-v0.9.6-win64-portable.zip`（18,885,952 字节，sha256 `c4a439cfd1e027576af6b98664b5c6bd722fa2dcb235e618e0591aa0e3658ca7`）+`dist/hermitix-twin-v0.9.6-x64.msi`（15,037,148 字节，sha256 `9aec441b667c91f0234f0b71cfdab98d11e084b064b018c6e001358c7c63abc6`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {7DE70E7C-C06D-435F-A831-B7ED861E416F} 存证 packaging/windows/product_code.txt），zip + MSI 双附件匿名下载复核 sha 均与本地一致；manifest latest=0.9.6。按「只保留最新版制品」策略，v0.9.5 Release（id 1408472）已移除（tag 保留）。已知限制：本环境进程沙箱无法运行 GUI 子系统进程（exe 级 e2e 与 GUI 冒烟待真机）；沿承全部真人走查批次（⑮⑭⑬⑫⑪⑩~⑦ + v0.7.1 七条 + v0.7.0 HDR 五条 + v0.8.0 五用例）。

**v0.9.5 已上线（Gitee Release id 1408472，按策略已被 v0.9.6 取代：tag 保留，制品记录见 dist/releases/v0.9.5.md）**：**凭证登录回执可见性收尾**（承接用户反馈「没有看到明确的回执显示」）——
- **回执不再被页判吞掉**：`UiMessage::LoginReport` 的落位旧实现带「页面 == 观看页」条件——引导卡弹出后页面若已因断线回落，回执只写日志、界面什么都不显示。现改为：只要本次连接有引导上下文（guide_state 在），回执到达即重弹卡片把结果摆到人眼前；结果同步观看页统计行（卡片被「知道了」收走后仍有显眼落点）；重试计数/锁定/授权记录（on_login_report）不再依赖页判。
- **超时提示补排查指引**：30 秒未回执的提示加上「打开主机「设置 → 显示日志区域」看是否有「收到凭证登录请求」」——把下一轮定位所需的主机侧证据直接告诉用户。
- 界面层改动，主机侧踢出/接回逻辑沿用 v0.9.4 未变。

验证：全 workspace **364 passed / 0 failed / 2 ignored**；clippy 零告警。制品：`dist/hermitix-twin-v0.9.5-win64-portable.zip`（18,924,983 字节，sha256 `7040eca6c1211c6b16ef99dba45aaaebfe2e911f6d22634edfbdaecb69128558`）+`dist/hermitix-twin-v0.9.5-x64.msi`（14,893,720 字节，sha256 `726273833ccee67c5f41a05eee9973f56d4c33774e0cb2e9059c9d5b4588d458`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {313E7ED6-CF79-4C48-AD14-E1813F7906EB} 存证 packaging/windows/product_code.txt），zip + MSI 双附件匿名下载复核 sha 均与本地一致；manifest latest=0.9.5。按「只保留最新版制品」策略，v0.9.4 Release（id 1408304）已移除（tag 保留）。已知限制：复测路径不变（主机被 mstsc 占用 → 观看端凭证登录 → 数秒内应见明确回执）；沿承 v0.9.4 全部边界（注销需权限 / app 在被接管远程会话内不硬踢 / 无已登录会话时引导本机解锁或开机自启链）；真机验证仍待批次 ⑬⑭。

**v0.9.4 已上线（Gitee Release id 1408304，按策略已被 v0.9.5 取代：tag 保留，制品记录见 dist/releases/v0.9.4.md）**：**凭证登录「踢出 RDP 占用 + 登录成功」**（详见《docs/研发实施/交接-凭证登录踢出RDP占用.md》）——
- **把占用控制台的 RDP 会话注销（踢出登录状态）**：口令校验通过后，先 `tscon` 接回被挤走的本机桌面，再对「占着控制台的远程会话（mstsc/RDP）」执行 `WTSLogoffSession` 注销——旧实现只把它挤到断开态（仍登录着、随时可重连），与「踢出」是两回事。安全边界：**绝不注销接管目标、也绝不注销应用自己的会话**（app 跑在被接管的远程会话里时如实告知，不硬踢）；注销失败（非管理员/占用方是别的账号）不阻断，桌面接回仍成功，回执注明「仍为断开态可重连」。
- **回执必达（超时护栏）**：`tscon` 外部命令改 10 秒超时即 kill——旧实现无超时，异常环境（会话切换中/挂起）若永不返回，主机校验线程挂着不放、回执永不到达，客户端只等到 30s 超时（用户观感「没有回执」）。口令校验全链（LogonUserW → tscon → 注销）现有界。
- **接管目标裁决强化**：同账号**本地**断开会话优先；**远程断开会话一律不作接管目标**（把它接上控制台与「踢出 RDP」目标相反）。引导卡 RDP/锁屏两态文案同步。

验证：全 workspace **364 passed / 0 failed / 2 ignored**（新增 4 单测：接管计划四路径）、clippy 零告警。制品：`dist/hermitix-twin-v0.9.4-win64-portable.zip`（18,924,358 字节，sha256 `32e03bddbf9103e4aa813b4d5b2f9eee56fcf89bee9d08a0c9aadcddb926831e`）+ `dist/hermitix-twin-v0.9.4-x64.msi`（14,889,624 字节，sha256 `a4161595a5cb3cac536d91017bff7c2a0dc369ff253a38cd95ecbd5590523c33`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {56C4C457-5714-4748-97EE-DCD983C894B8} 存证 packaging/windows/product_code.txt），zip + MSI 双附件匿名下载复核 sha 均与本地一致；manifest latest=0.9.4。按「只保留最新版制品」策略，v0.9.3 Release（id 1407920）已移除（tag 保留）。已知限制：注销远程会话需权限（会话归属者/管理员）；app 在被接管的远程会话内时回执如实告知、不硬踢自己（该形态的应用自重启恢复未做，属后续分期）；主机无任何已登录会话时仍引导本机输入口令/开机自启链；**本版未做实机验证**（本机无法安全构造 mstsc 占用现场），真机行为待验收批次 ⑬。

**v0.9.3 已上线（Gitee Release id 1407920，按策略已被 v0.9.4 取代：tag 保留，制品记录见 dist/releases/v0.9.3.md）**：**单实例配置项生效修复 + 发版链加固**（详见《docs/研发实施/交接-单实例配置项失效修复.md》）——
- **设置页「同时只运行一个实例」开关真正生效**：单实例本是**两层独立防护**（Win32 命名互斥体 + GApplication 唯一语义），旧实现让开关只旁路互斥层、NON_UNIQUE 标志只认调试变量 HT_ALLOW_MULTI（release 构建已编译期剔除）——关掉开关后第二实例仍被 GApplication 经 D-Bus 转交首实例后静默退出，设置页文案「关闭后下次启动可多开」名存实亡。修复：纯函数 `multi_instance_wanted` 作两层防护唯一裁决出口（来源 = 设置页开关[持久化] 或 HT_ALLOW_MULTI=1[仅 debug]）。
- **真实构件双向实证**（用户实例运行中，隔离数据目录 + 完整合法 config）：开关关闭 → 第二 release 实例真实并行运行（建窗/mDNS 广播/存活；修复前静默 exit 0）；开关开着（默认）→ 互斥层退出并留日志，默认防护零回归。
- **发版链加固**：`release.sh` prune 旧制品改「尽力而为」——旧 bundle 被运行中实例占用（Windows EBUSY）时留告警跳过、不再中断发版链（v0.9.2 首跑即因此步中断，MSI 段靠 `PUBLISH_FROM=msi` 续跑才收尾；本轮 prune 告警跳过正常闭环）。

验证：全 workspace **360 passed / 0 failed / 2 ignored**（357 + 3 新增单测）、clippy 零告警。制品：`dist/hermitix-twin-v0.9.3-win64-portable.zip`（18,913,936 字节，sha256 `0fe290e75ce18c7cd7dad381aa23a3c4c3e88299073af73450e2c51b9f351104`）+ `dist/hermitix-twin-v0.9.3-x64.msi`（14,869,144 字节，sha256 `bb64a156f0949c40f5738a89f339a899705fa753702c4d9011fa4c5fba9b566d`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {F6F2B305-8AB7-408E-86CE-F4BF177D260A} 存证 packaging/windows/product_code.txt），zip + MSI 双附件匿名下载复核 sha 均与本地一致；manifest latest=0.9.3。按「只保留最新版制品」策略，v0.9.2 Release（id 1407725）已移除（tag 保留）。已知限制：多开生效时机 = 下次启动（Application 标志进程级绑定；设置页文案本就是此口径）；真人走查项沿承 v0.9.2 段全部（⑪ 凭证登录 RDP 占用 + ⑦~⑩ + v0.7.1 七条 + v0.7.0 HDR 五条 + v0.8.0 五用例）+ 本版批次 ⑫。

**v0.9.2 已上线（Gitee Release id 1407725，按策略已被 v0.9.3 取代：tag 保留，制品记录见 dist/releases/v0.9.2.md）**：**凭证登录「RDP 登录中主机无效」报障修复**（详见《docs/研发实施/交接-凭证登录RDP占用修复.md》）——
- **口令通过后一律尝试交还控制台**：旧实现在主机处于「锁屏/安全桌面」时直接放弃恢复桌面、只提示「请本机解锁」；实际上 RDP 占用主机时本机用户的会话只是被挤到**断开态**（桌面仍在内存），`tscon` 接回即恢复。目标会话裁决：同账号**断开**会话优先（本进程断开会话优先于其他同账号会话，防「接回一个、踢掉自己」的会话乒乓）、枚举不可用回落本进程会话、**别人的会话绝不接回**；账号名三种输入形式（`域\用户` / `用户@域` / `.\用户`）统一归一，与 WTS 回报账号对拍；口令校验通过后含锁屏态一律尝试交还。
- **主机侧环境性采集失败宽限**：主机停在登录界面 / 会话 0 / 桌面被远程会话占用时截屏被拒，不再当场结束会话——120s（与客户端 `needs_guidance` 首帧宽限同源、双边有界对齐）内 1s 退避重试，桌面交还成功后重建采集管线自然续推；网络/协议类错误不宽限、超限终断。
- **引导卡步骤文案同步**：「发送凭证登录」提前为第一步，注明校验通过后自动尝试交还控制台、失败或真锁屏才需本机输口令。

验证：全 workspace **356 passed / 0 failed / 2 ignored**（新增 10 单测：目标会话裁决 8 + 采集宽限 1 + WTS 真实 FFI 对拍 1）、release-profile twin **126/0**、clippy 零告警。制品：`dist/hermitix-twin-v0.9.2-win64-portable.zip`（18,911,547 字节，sha256 `2be63faab1c76dd754e85cdf7aa31cce9cef7782dad8324fbd0ecdb95bda1224`）+ `dist/hermitix-twin-v0.9.2-x64.msi`（14,860,952 字节，sha256 `c77c1fbff064f670335440bf8c9120e2635e7b0fcf8e8d32ae790fc302577eb0`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {569AE984-1502-4BA1-91FF-F874C97060E2} 存证 packaging/windows/product_code.txt），zip + MSI 双附件匿名下载复核 sha 均与本地一致；manifest latest=0.9.2。按「只保留最新版制品」策略，v0.9.1 Release（id 1407252）已移除（tag 保留）。已知限制：真锁屏（无断开会话可接回）仍须本机输口令（Windows 禁止向安全桌面注入输入，AutoAdminLogon 仅重启后生效）；主机停在登录界面且无任何已登录会话时如实告知、不谎称「已在控制台」；无人值守自动进入桌面仍走开机自启链；真人走查项沿承 v0.9.1 段全部 + 本版批次 ⑪（主机被 RDP/远控占用停登录界面 → 观看端凭证登录 → 主机桌面恢复、画面自动续推）。

**v0.9.1 已上线（Gitee Release id 1407252，按策略已被 v0.9.2 取代：tag 保留，制品记录见 dist/releases/v0.9.1.md）**：**安全收口——调试开关从正式发布构建中编译期剔除**。此前 `HT_DUMP_PIN`（配对码落盘）、`HT_PIN_STATIC`（暂停配对码轮换）、`HT_SHOW_LOOPBACK`（本机回环条目）、`HT_ALLOW_MULTI`（多开旁路）四个调试开关虽默认关闭，但代码与字符串常量一直存在于 release 二进制中。本版起经 `cfg(debug_assertions)` 门控，正式构建中上述代码路径与字符串**完全消失**（已做二进制级验证）；调试能力仅保留在 debug 构建供 e2e 脚本使用（`scripts/dual_instance_e2e.ps1` 已改指 debug 二进制）。保留项（非调试代码）：`HERMITIX_DATA_DIR`（paths 落盘总闸，单测纪律依赖）、`HT_EMBED_RES`（打包构建开关）、`HT_TEST_PORT`（原本即 cfg(test) 门控）。

验证：debug 门禁 **347 passed / 0 failed**、release-profile twin 单测 **116/0**（被剔除用例正确排除）、clippy 零告警；binary grep 验证 release exe 中调试开关字符串完全消失。制品：`dist/hermitix-twin-v0.9.1-win64-portable.zip`（18,915,522 字节，sha256 `0e8e8d34…cfad06`）+ `dist/hermitix-twin-v0.9.1-x64.msi`（14,885,528 字节，sha256 `62b7b8c5…9bf99f2`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {9ECA2AF0-AA8B-418D-A2DB-205E2C0FF227} 存证 packaging/windows/product_code.txt），zip + MSI 双附件匿名下载复核 sha 均与本地一致；manifest latest=0.9.1。按「只保留最新版制品」策略，v0.9.0 Release（id 1407092）已移除（tag 保留）。已知限制：同机双实例 e2e 必须使用 debug 二进制；真人走查项沿承 v0.9.0 段（⑦~⑩ 四批 + v0.7.1 七条 + v0.7.0 HDR 五条 + v0.8.0 按键映射五用例）。

**v0.9.0 已上线（Gitee Release id 1407092，按策略已被 v0.9.1 取代：tag 保留，制品记录见 dist/releases/v0.9.0.md）**：**无人值守恢复链与远程可达性双主题**——四项产品级可配置功能构成「远程开机不可用场景下的完整恢复链」（详见《交接-静态主机F-DIS-003》《交接-保持登录状态R1》《交接-一键重启R3》《交接-开机自启R3》）：
- **静态主机（F-DIS-003，跨网段兜底）**：设置页高级「静态主机」手工登记（地址可带 :端口，缺省 48010；上限 16 台；即时持久化）；登记后进入「远程协助他人」下拉（📌 标注，与发现条目同址去重），信任判定恒按长期公钥，握手/互信链与发现主机完全同构；mDNS 自动发现仍是第一路径。
- **保持登录状态（R1）**：屏保守卫 `ScreenSaverOff`（SPI 双保险禁用，进入读原值、退出恢复原值）；常亮/屏保守卫生命周期上移到 host 线程启动处——覆盖「等连接」+「推流中」两段，此前等连接期间照样锁屏掉登录；设置页开关（默认开）。只压「无操作触发屏保→锁屏」路径，主动 Win+L/组策略/第三方锁屏不覆盖。
- **一键重启主机（R3 前半）**：协议层 stream=8 指令/stream=9 回执双向流（复用会话密钥，AAD 绑 session+epoch+stream+seq 防重放）；主机 `ExitWindowsEx` 失败回落 `shutdown /r`，**先回执后执行**；观看页破坏性按钮（配置默认关→按钮显隐→二次确认三重闸）；断开重连由既有退避链自动承接。
- **无人值守·开机自启（R3 后半）**：schtasks ONSTART 计划任务（/RL HIGHEST，开机即触发）+ Windows 自动登录（Winlogon AutoAdminLogon 三件套 + DefaultPassword，与系统 netplwiz 同机制，开启对话框强告知「口令注册表 REG_SZ 可被高权限程序读取」的固有边界）；按需提权（应用默认普通用户身份，仅开启/关闭时 ShellExecuteW runas 拉起自身 apply 子命令，UI 线程零阻塞）；口令经 tmp 暂存读后即删，不进命令行/config/日志/备份；关闭即清任务与 Winlogon 四项。

验证：全 workspace **347 passed / 0 failed** 测试通过（autostart +7 单测）、clippy 零告警。制品：`dist/hermitix-twin-v0.9.0-win64-portable.zip`（18,915,917 字节，sha256 `9bd0da50…bd9e3`）+ `dist/hermitix-twin-v0.9.0-x64.msi`（14,881,432 字节，sha256 `7147eed2…e20df`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {3DA6A9AC-986A-4A77-A366-33038AEDCF5E} 存证 packaging/windows/product_code.txt），zip + MSI 双附件匿名下载复核 sha 均与本地一致；manifest latest=0.9.0。按「只保留最新版制品」策略，v0.8.0 Release（id 1404090）已移除（tag 保留）。已知限制：真人走查项 UI 验收清单 ⑦（静态主机）/⑧（保持登录）/⑨（一键重启）/⑩（开机自启，需真实重启）四批待双机闭环；一键重启非 Windows 主机恒 Unsupported、EWX_FORCE 强制关应用不保存（对话框已明示）；开机自启对 Microsoft 账户机器可能不生效（系统策略/两步验证）；R1 屏保抑制不覆盖主动锁屏/组策略/第三方工具；F-LOGIN-UNLOCK 锁屏档增强（IDD+VHF）依赖 EV 证书（RK-05）按分期未纳入。

**v0.8.0 已上线（Gitee Release id 1404090，按策略已被 v0.9.0 取代：tag 保留，制品记录见 dist/releases/v0.8.0.md）**：**按键映射（Keymap）重构 P2–P4 全链交付**（详见《交接-按键映射P4组合工具条》《交接-按键映射P3-Nack与自检ping》）：
- **三层按键分配（P2）**：`KEY_LOCAL_RESERVED` 预算表数据化（F11/ESC/Ctrl+Q/Ctrl+M/Ctrl+,/F1，accel 注册由表驱动且单测对拍）；未登记键走既有 `InputEvent::Key` 直通（存量配置零变化）；修饰状态机按下时刻快照 + 三层采集归一 `plan_key_event`，组合走协议 v2 `Chord`——修「Shift+End/Alt+字符丢修饰」；组合释放用同快照发对称 Chord Up，修「先松修饰后松主键 → 主机修饰卡住」。
- **结构化配置模型与迁移（P3）**：`KeyBinding{from, to}` 取代纯字符串；每行「源=目标」+ `#` 注释 + 行内校验带行号；旧 JSON 配置自动迁移（坏行跳过不阻断启动，v0.5.3 的 `f12=delete` 升级后仍转发 Delete）；落库前整表校验，空映射行内红字拒绝。
- **设置页按键配置 UI（P3）**：组合录制控件（捕获真实组合取代手打黑话）、生效键表（协议键名 + 中文展示名双列）、行内校验红字（目标键名/重复源/映射到 L0 键即时拒绝）、「高级文本」折叠入口（双语法批量导入）。
- **Nack 回执链 + 自检 ping（P3）**：主机注入失败回 `Nack{seq, reason}`，`reason` 带 `#[serde(default)]` 兼容旧端载荷；设置页「自检 ping」逐条发探测 Chord，2s 超时收口，逐行标注「未在对端生效」+ 主机分类原因——修「配错映射后按键静默无反应」。
- **组合工具条（P4）**：本机被 OS 吞掉的系统组合（Alt+Tab / Alt+F4 / Ctrl+Alt+Del / Ctrl+Shift+Esc / Win+D / Win+L / Win+Tab / PrtSc）由屏内工具条显式合成发送，**不引全局钩子**；常规态顶栏常显可折叠，沉浸态随鼠标唤起后与退出条同节律淡出（Q2 拍板「不引入新全局悬浮层」）；Tab 聚焦 + Enter 发送（4.8 可访问性）；主机拒绝时 3 秒非模态 toast 指向具体组合 + 原因（设计 4.7）。
- **底层**：`printscreen` 进协议字典（字典/展示名/键名表三处 + 主机注入映射）；新增**字典↔注入跨 crate 对拍单测**，防「客户端校验过、主机静默丢键」；Nack 通道固定集与自检探针复用同一回执通道，靠 seq 域分流，不新开端口（Q5）。

验证：全 workspace **320 passed / 0 failed** 测试通过、clippy 零告警；GUI 冒烟通过（解压 zip 以 HERMITIX_DATA_DIR 隔离数据目录启动，窗口标题「Hermitix Twin」单份、图标搜索路径注册、Host 广播 48010、跨 1 分 40 秒无崩溃、退出后进程零残留；冒烟后台任务退出码 127 系外部 Stop-Process 强制终止所致，stdout/stderr 均空，非应用崩溃）。制品：`dist/hermitix-twin-v0.8.0-win64-portable.zip`（18,863,822 字节，sha256 `d0b81387…99dda`）+ `dist/hermitix-twin-v0.8.0-x64.msi`（14,836,376 字节，sha256 `df14cd1d…615fc`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {00A15C8C-159E-4796-A03D-B76449CEC5CF} 存证 packaging/windows/product_code.txt），zip + MSI 双附件匿名下载复核 sha 均与本地一致；manifest latest=0.8.0。按「只保留最新版制品」策略，v0.7.1 Release（id 1403889）已移除（tag 保留）。已知限制：按键映射各特性需真人双机走查里程碑验收用例 1–5（尤其用例 5：本机按 Alt+Tab 不被应用收到 + 工具条按钮键盘发送 Alt+Tab 到对端）；键名标准仍沿用旧字典（`f1`/`kp_1`…），整体迁移 Web `KeyboardEvent.code` 是后续分期；组合工具条的主机「不支持集」预探测已实现（协议层 WIN 修饰事实经 ACK 尾字节回报并置灰 Win 系组合，语义边界与实现见 docs/研发实施/交接-按键映射P4组合工具条.md §8；OS 级吞键仍由 Nack 回执兜底）；v0.7.1 七条与 v0.7.0 HDR 五条真人验收沿承待验；触摸 P2、显示模式 P2/P3、多语言 P2/P3 按既定分期未纳入本版。

**v0.7.1 已上线（Gitee Release id 1403889，按策略已被 v0.8.0 取代：tag 保留，制品记录见 dist/releases/v0.7.1.md）**：**五项报障修复 + 部署治理收尾**（详见《交接-五项报障修复-v0.7.1》《交接-C盘输出治理》）：
- **远程登录卡死健壮化（三层修复）**：① 客户端视频看门狗新增 `auth_pending` 登录在途感知，口令发送后 45s 宽限内暂停「流停滞误拆会话」；② 主机口令校验移出输入线程（短命线程 `host-auth` + 共享回执发送器保 seq 递增），修「登录到一半连接被存活判定误杀」；③ UI 回执 30s 倒计时，超时给明确重试/重连指引，不再永远停在「正在校验」。
- **自动更新嵌套与不生效**：helper 备份/替换/回滚三行统一 `/MIR` + 排除 `backup/logs/tmp` 与用户数据文件（嵌套根因：备份行把上次 backup 整个吞进新备份；不生效根因：`/E` 只加不删，旧版残留共存）；重启行 `start /D` 固定工作目录。
- **鼠标漂移卡顿缓解**：输入线程提至最高优先级、媒体线程次高（仅 Windows）。
- **远程桌面模糊指引**：设置页新增分辨率实时提示（native 不误报、低于桌面提示画面缩小、多屏取最大面积），档位映射与保存链路一致化。
- **登录页布局**：用户名/密码由左右并排改为上下堆叠两行，视觉令牌不变。
- **部署治理**：`release.sh` 固化 dist 旧制品自动清理（清后 109M，v0.7.1 起只留当前版）；`paths::app_data_dir()` 三级解析 + `on_system_drive()` 软护栏，全新 MSI 默认安装落 D 盘、C 盘零输出（历史残留复核不存在）。

验证：全 workspace **275/275** 测试通过（2 ignored）、clippy 零警告。制品：`dist/hermitix-twin-v0.7.1-win64-portable.zip`（18,821,643 字节，sha256 `ddd44836…8154`）+ `dist/hermitix-twin-v0.7.1-x64.msi`（14,791,320 字节，sha256 `6652c270…3951`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {0CBD3A13-F045-4FE4-AAA6-78BC921CCDB3} 存证 packaging/windows/product_code.txt），zip + MSI 双附件匿名下载复核 sha 均与本地一致；manifest latest=0.7.1。按「只保留最新版制品」策略，v0.7.0 Release（id 1402935）已移除（tag 保留）。已知限制：五项修复均需真人双机闭环验收（登录不中断/更新后 backup 无嵌套/鼠标跟手/提示行/堆叠布局）；输入提优仅 Windows；显示模式 P2/P3、触摸 P2、按键映射 P2-P4、多语言 P2/P3 属 v0.7.x/v0.8。

**v0.7.0 已上线（Gitee Release id 1402935，按策略已被 v0.7.1 取代：tag 保留，制品记录见 dist/releases/v0.7.0.md）**：**R1 HDR 10bit 链路全链落地**（详见《交接-v0.7.0发版》）：
- **HDR 桌面探测与实况（P1）**：DXGI `IDXGIOutput6::GetDesc1` 检测 HDR10（PQ BT.2020）桌面；设置页「HDR 桌面」实况行按 GPU 管线实际生效的输出每秒重探，探测失败保守按 SDR。
- **主机 HDR 链（P2-B）**：桌面 HDR 时 DuplicateOutput1 协商 R10G10B10A2 采集（失败回落 DuplicateOutput）→ GPU VP BT.2020 PQ → YCbCr G2084 P2020 → MF HEVC Main10 异步编码（5s deadline 保护）；**五条件发送门**（桌面 HDR × 对端 HEVC 能力位 × 协议 v2 × 编码档自动 × 本机 Main10 编码器）缺一即回落 H.264 SDR，建成后试采帧一致性检查防 HDR 开关抖动热循环；HDR 帧附加 `FrameMeta{Hdr10,Bt2020Pq,max_luminance}`。
- **客户端 HDR 回放（P2-C）**：本机有「HEVC 输入 × P010 输出」同步解码器才在 HELLO 置能力位（无则不上报、主机全链 SDR）；HEVC Main10 同步解码（SPS 自解析定尺寸 + VPS/SPS/PPS 参数前置 + 低延迟）；输出恒 P010 不降级 NV12；P010→BGRA 全管线（有限范围归一 → PQ EOTF → Reinhard 203nit 色调映射 → BT.2020→709 → sRGB）；协议 v2 魔数守卫剥离 FrameMeta（幂等）；首帧 HDR 上报「HDR 10bit 流已接入（PQ 色调映射至 SDR 呈现）」、观看页统计行实时追加「HDR 10bit（PQ→SDR）」；无解码器显式报错并指引关主机 HDR 推送或装组件，不黑屏。
- **兼容性**：v0.6.x 对端不上报能力位 → 全链 H.264 SDR 行为不变；协议按 v1 协商不附加 FrameMeta；两端 v0.7+ 桌面退出 HDR 即自动回落 SDR 不中断会话。

验证：全 workspace **287/287** 测试通过（2 ignored）、clippy 零警告；GUI 冒烟通过（窗口标题 Hermitix Twin 单份、图标搜索路径注册、跨 3 分 30 秒无崩溃、进程零残留）。制品：`dist/hermitix-twin-v0.7.0-win64-portable.zip`（18,804,822 字节，sha256 `3c91e4f6…ce37`）+ `dist/hermitix-twin-v0.7.0-x64.msi`（14,791,316 字节，sha256 `978f9881…14e0`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {9D922920-6B1D-4F35-B408-6CB9D63B7A86} 存证 packaging/windows/product_code.txt），zip + MSI 双附件匿名下载复核 sha 均与本地一致；manifest latest=0.7.0。本版经 `scripts/publish.sh` 一键编排发布（全链无人工干预一次通过）。按「只保留最新版制品」策略，v0.6.0 Release（id 1400256）已移除（tag 保留）。已知限制：启动即占用端口 48010（同机多实例第二实例提示启动失败，不影响使用）；HDR 为「呈现侧 PQ→SDR 色调映射」，不追求双端 HDR 直显；HDR 链五条验收项待真人双机闭环（见 UI验收清单）；MSI 代码签名待证书（RK-05）；显示模式 P2/P3、触摸 P2、多语言 P2/P3、按键映射 P2-P4 属 v0.7.x/v0.8。

**v0.6.0 已上线（Gitee Release id 1400256，按策略已被 v0.7.0 取代：tag 保留，制品记录见 dist/releases/v0.6.0.md）**：**v0.6 特性矩阵第一期五项 + 协议层 v2**（详见《交接-v0.6.0发版》）：
- **被控端保持屏幕开启（R5）**：主机推流会话期间申请 ES_DISPLAY_REQUIRED 电源状态并每 30s 续期，会话结束恢复原策略；防锁屏导致 DXGI 黑屏。默认开，`config.keep_display_awake` 可关。
- **视频编码器/解码器选择（R4）**：设置页三档选择（默认「自动」= 原探测-回退链）；强制档不可用时明确提示并回落 JPEG；新增「当前生效编码器」实况行（推流中随每秒统计上报）。
- **显示模式：仅电脑屏幕/仅第二屏（R6 P1）**：应用内推流语义，不改系统显示拓扑；旧配置 `capture_monitor>0` 一次性迁移保推副屏行为（纯函数迁移含单测）。
- **远程桌面触摸屏操作（R3 P1）**：观看窗单指点击/拖动=鼠标移动+左键（触摸板语义，多指次要触点忽略）；协议新增 Touch 事件，旧对端显式拒绝不静默。
- **界面多语言（R2 P1）**：设置页「界面语言」简体中文/English，切换即时重设静态文案（导航/页头/分区/按钮）；动态消息文案 P2 抽取后热切换（重启完全生效，界面有提示）。内嵌双词条表 + 应用目录 `locales/{code}.json` 按键覆盖（社区翻译入口）。
- **协议层 v2**：PROTOCOL_VERSION 升 2 + HXP1 版本协商；新增 Chord/Nack/Touch/FrameMeta 事件族（为 v0.7/v0.8 按键映射与 HDR 铺路，本版仅 Touch 接入实际链路）。

验证：全 workspace **263/263** 测试通过（2 ignored）、clippy 零警告；GUI 冒烟通过（窗口标题 Hermitix Twin 单份、图标搜索路径注册、跨 35s 无崩溃、进程零残留）。制品：`dist/hermitix-twin-v0.6.0-win64-portable.zip`（18,782,887 字节，sha256 `87780eab…06e9`）+ `dist/hermitix-twin-v0.6.0-x64.msi`（14,774,932 字节，sha256 `cbd6bf47…9159`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {8FCD9CFF-D389-4D3D-8D17-73D89DD7C583} 存证 packaging/windows/product_code.txt），zip + MSI 双附件匿名下载复核 sha 均与本地一致；manifest latest=0.6.0。本版经 `scripts/publish.sh` 一键编排发布（第二次端到端实跑，全链无人工干预一次通过）。按「只保留最新版制品」策略，v0.5.4 Release（id 1398423）已移除（tag 保留）。已知限制：启动即占用端口 48010（同机多实例第二实例提示启动失败，不影响使用）；多语言动态文案与双指/长按触摸手势属 P2；R1 HDR、复制/扩展双路同推、按键映射 P2-P4 属 v0.7/v0.8。

**v0.5.4 已上线（Gitee Release id 1398423，按策略已被 v0.6.0 取代：tag 保留，制品记录见 dist/releases/v0.5.4.md）**：**四项用户报障修复 + 统计行显隐开关 + bundle 图标主题落位**（详见《交接-v0.5.4发版》）：
- **互信列表删掉最后一条后 UI 不刷新**：删除路径产生的签名与「空列表」签名撞车（空串重叠）；条目数纳入签名，重构为纯函数 `trusted_list_signature`（含单测）。
- **设备管理页点击记录被踢回「远程协助」页**：点击改为「选中主机 + 就地反馈」（`dev_select_hint` 显示已选主机/离线与下一步指引），配对码仍由用户自行前往远程协助页输入。
- **自动更新下载完成后永不自动安装**（实证 `updater.log` 卡在 `auto-apply deferred: session active`）：v0.5.1 起冷启动默认开主机，后台广播也构造 runtime，旧判据 `runtime.is_some()` 误判为会话中；改为真实会话标志 `session_active`（StreamingHost / Connecting·Watching·Reconnecting 置真，HostWaiting / Failed / stop_session 置假）。
- **设置页滚动滚轮误改配置值**：12 个 ComboBoxText/Scale 统一挂滚轮拦截（吞事件并驱动外层滚动），滚轮只滚页面不改值。
- **bundle 图标主题落位修复**：`make_windows_bundle.sh` 先建 `share/icons/` 父目录再复制，Adwaita 必落为 `share/icons/Adwaita/` 子目录，产物自检（index.theme + symbolic SVG 非空）失败即硬失败——v0.5.3 用户机 MSI 装后侧栏 symbolic 图标全部缺失占位的根因。
- **统计行显隐开关**：设置页新增「显示帧率/码率等统计」开关，控制主机页与观看页两处统计 Label 显隐；默认显示，`config.show_stats` 持久化，仅影响展示、不影响统计/推流/解码。

验证：全 workspace **80/80** 测试通过（2 ignored）、clippy 零警告；bundle 860 文件（新增 Adwaita/hicolor 图标主题闭包）；GUI 冒烟通过（窗口标题 Hermitix Twin 单份、图标搜索路径注册、跨 35s 无崩溃、进程零残留）。制品：`dist/hermitix-twin-v0.5.4-win64-portable.zip`（18,725,745 字节，sha256 `027746b8…9d9d`）+ `dist/hermitix-twin-v0.5.4-x64.msi`（14,742,164 字节，sha256 `3945be82…1b7c`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {D319C999-DD10-41EF-9AEC-C6ABE2281E1B} 存证 packaging/windows/product_code.txt），zip + MSI 双附件匿名下载复核 sha 均与本地一致；manifest latest=0.5.4。本版经 `scripts/publish.sh` 一键编排发布（首次端到端实跑，途中修复其 bump 段未同步 Cargo.lock 的缺陷）。按「只保留最新版制品」策略，v0.5.3 Release（id 1396750）已移除（tag 保留）。已知限制：启动即占用端口 48010（同机多实例第二实例提示启动失败，不影响使用）。

**v0.5.3 已上线（Gitee Release id 1396750，按策略已被 v0.5.4 取代：tag 保留，制品记录见 dist/releases/v0.5.3.md）**：**断开重连看不到设备修复（用户报障）+ 静止桌面新观看端黑屏修复**（详见《交接-v0.5.3发版》）：
- **断开连接后设备列表空白 / 无法重连（用户报障）**：根因是 mDNS 监听流语义——mdns-sd 只在「实例出现 / PTR-SRV-TXT 记录变化」时推 `ServiceResolved`，对端主机记录恒定不变，首次解析后监听流即静默，而本机 30s 摘除超时远短于 PTR 记录缓存寿命，在线主机 30 秒后被判死移除。修复：发现保活——客户端页每 15 秒调用 `Discoverer::requery()`（`stop_browse` 连带清服务类型缓存后再 `browse()`，全新网络查询；活对端必然重新应答刷新 `last_seen`，离线对端缓存不能续命正常回收）。全程走 mdns-sd 公开 API。
- **静止桌面新观看端黑屏无首帧**：DXGI 桌面复制在画面不变时无帧可吐（v0.3.0 待机设计），观看端静止期接入时全链路就绪但视频分片为 0。修复：静止分支借 CPU(GDI) 补发当前桌面一帧；新观看端强制 IDR；2s 周期重同步；trait 新增 `VideoEncoder::request_keyframe`。纯函数 `standby_refresh_due` 单测覆盖节拍。

验证：全 workspace **78/78** 测试通过（2 ignored）、clippy 零警告、release 构建通过、release.sh 测试门禁连跑两轮全绿（`--test-threads=1`，43.19s / 43.09s）。新增跨进程 e2e 两例（`tests/requery_e2e.rs` + `src/bin/peer_advertiser.rs`）：① 活对端重查后 `last_seen` 被刷新；② 猝死对端（无 goodbye 硬杀）不被缓存重放复活。制品：`dist/hermitix-twin-v0.5.3-win64-portable.zip`（18,708,353 字节，sha256 `e202ad51…8a95`）+ `dist/hermitix-twin-v0.5.3-x64.msi`（14,693,004 字节，sha256 `1171bb3a…769a`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {A582AAED-3BB9-4592-B556-E75AE9F1EA97} 存证 packaging/windows/product_code.txt），zip 匿名下载复核 sha 与本地一致；manifest latest=0.5.3。按「只保留最新版制品」策略，v0.5.2 Release（id 1394267）已移除（tag 保留）。已知限制：启动即占用端口 48010（同机多实例第二实例提示启动失败，不影响使用）。

**v0.5.2 已上线（Gitee Release id 1394267，按策略已被 v0.5.3 取代：tag 保留，制品记录见 dist/releases/v0.5.2.md）**：**本机发现过滤 + 标题栏机制回归 + 会话提示乱码修复**（详见《交接-v0.5.2发版》）：
- **对端列表不再出现本机**：发现服务按「广播 ID + 本机地址集合」双重过滤自身条目，并修掉重启后旧 pid 残留条目匹配不到导致本机重复出现的问题（v0.5.1 实机回归）。
- **标题栏回归 GTK 默认机制**：应用名 + 版本走 HeaderBar title_widget（居左），移除「空容器占位抑制中央标题」的自造轮子 hack；halign 死代码清理。
- **Windows 会话提示乱码修复**：tscon 等系统工具输出按系统 ANSI 代码页（MultiByteToWideChar/CP_ACP）解码，替代错误的 UTF-8 lossy 解码——失败提示不再出现 U+FFFD 替换符。
- **主题细节**：色板与控件样式微调。

验证：全 workspace **223/223** 测试通过、clippy 零警告、release 构建通过、release.sh 测试门禁全过。制品：`dist/hermitix-twin-v0.5.2-win64-portable.zip`（18,705,570 字节，sha256 `7cb80470…06f6a`）+ `dist/hermitix-twin-v0.5.2-x64.msi`（14,713,484 字节，sha256 `9238b45f…8274`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {421CD1A6-5E58-4DAA-B065-7563FD9903B9} 存证 packaging/windows/product_code.txt），zip + MSI 双附件匿名下载复核 sha 均与本地一致；manifest latest=0.5.2。按「只保留最新版制品」策略，v0.5.1 Release（id 1393929）已移除（tag 保留）。已知限制：启动即占用端口 48010（同机多实例第二实例提示启动失败，不影响使用）。

**v0.5.1 已上线（Gitee Release id 1393929，按策略已被 v0.5.2 取代：tag 保留，制品记录见 dist/releases/v0.5.1.md）**：**v0.5.0 制品实机反馈的 7 项界面问题修复**（UI 修复批次，无协议/网络/存储行为变更；详见《交接-UI七项修复-v0.5.0后》）：
- **远程协助本机默认打开**：冷启动即进入主机模式（present 后走开关同一 notify 链路——广告/配对码/识别码卡/状态行全同步，与手动打开同一入口）；每次启动默认共享，可随时「停止共享」。
- **配对码自动轮换周期 30s→60s**（用户原话「调整为1分钟」）：常量 + 文案同口径。
- **日志栏正常收起**：根因 = GtkPaned 不因子件隐藏而收缩窗格（sash 原位保留致底部空白带）；修复 = 收起时显式把 sash 压至末端 + 迟一拍重试收敛（`snap_log_sash_to_collapsed`，`log_sash_guard` 防程序置位被误判拖拽持久化）。
- **界面配色斑秃收编**（「颜色一块一块」）：theme provider 补齐 GTK 默认残留——普通 ListBox 行 hover/selected（设备/互信/设置页系统蓝块）、`frame > border`（日志面板/视频画布外框环）、`paned > separator`（sash）、`combobox button`（内部按钮含默认 box-shadow），全部随 8 套色板；导航行规则特异性更高不受影响。
- **左上角多余标题移除**：顶栏「Hermitix Twin」应用名标签删除（侧边栏品牌头为唯一名称位），死 CSS 类同步清除。
- **导航四字中文**：远程协助 / 设备管理 / 系统设置（页头大标题同步）。
- **窗口按钮「多了一份」修复（CSD 架构迁正）**：v0.4.9 的 GdkToplevel 层 `set_decorated(false)` 实机未生效（原生 □—× 与自绘按钮并存）；改走 v0.4.9 第一阶段实证有效的 `GtkWindow::set_decorated(false)`，自绘 header 从 `set_titlebar` 退位为内容区顶部子件（否则 title_box 整体隐形）+ GdkToplevel 层双保险。右上角只剩一套自绘按钮，HeaderBar 拖动移窗不依赖 titlebar 注册。

验证：全 workspace **223/223** 测试通过（新增色板 CSS 结构守卫单测 `all_palettes_css_is_structurally_sound`）、clippy 零警告、release 构建通过、release.sh 测试门禁全过。制品：`dist/hermitix-twin-v0.5.1-win64-portable.zip`（18,703,073 字节，sha256 `64fee44f…b6ad`）+ `dist/hermitix-twin-v0.5.1-x64.msi`（14,713,484 字节，sha256 `e0a5cb17…5691`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {6153C85C-6081-46EB-B4B0-919E4E3B858A} 存证 packaging/windows/product_code.txt），zip + MSI 双附件匿名下载复核 sha 一致；manifest latest=0.5.1。按「只保留最新版制品」策略，v0.5.0 Release（id 1393360）已移除（tag 保留）。已知限制：本批发版会话无桌面显示环境，GUI 冒烟未跑（release 构建 + 全量测试门禁已过）——真人观感走查见《UI验收清单》D72–D78；启动即占用端口 48010（同机多实例第二实例提示启动失败，不影响使用）。

**v0.5.0 已上线（Gitee Release id 1393360，按策略已被 v0.5.1 取代：tag 保留，制品记录见 dist/releases/v0.5.0.md）**：本版合并两个批次——**v0.4.9（CSD 标题栏二段修复 + 底部状态栏）**与 **v0.5.0（自动更新全功能）**。
- **CSD 标题栏回归修复**（用户实机反馈「右上角关闭/最小化/最大化没了，也不能移动窗口」）：根因经 gtk-4-24 源码实证——`GtkWindow::set_decorated(false)` 把 `set_titlebar` 注册的整个 HeaderBar 置为不可见（按钮消失与不能移窗同根）。修复为分层开关：GdkToplevel 层 `set_decorated(false)`（去原生边框）+ GtkWindow 层恒 `decorated=true`（放行自绘标题行）+ HeaderBar 补 `GestureDrag`→`begin_move` 拖窗（阈值 6px 后 claim，点按钮与拖空白互不抢占）；沉浸模式切换不再触碰 `set_decorated`。
- **底部状态栏恒可见**（用户需求「界面下方添加状态栏，含折叠/展开日志区域的小按钮；日志区域支持手动调整大小/高度」）：日志区改为状态栏内可折叠面板，高度拖动持久化（800ms 防抖落盘）+ 展开 snap 恢复；删除 `chrome_status_was_visible` 字段（不兼容旧代码纪律）。
- **自动更新全功能**（用户原话：「定期检查服务器上的最新版本信息，检查间隔可配置且最短为每分钟一次；一旦发现新版本，自动下载并安装更新，随后自动重启应用并切换到新版本运行（可配置）。要求更新过程中保留用户数据和配置，若下载或安装失败需自动重试或回滚到当前稳定版本，并记录更新日志以便排查问题。」）：① 检查周期分钟化——`update_interval_min`（默认 360，钳制 1..=525600，0=仅手动），设置页 10 档（仅手动/每分钟/5/15/30 分钟/1/6/12 小时/每天/每周），周期线程改常驻轮询（60s 粒度判 stop/到期）+ `busy` swap 防与手动任务并发写同一文件；② 发现新版自动下载（`auto_download`）；③ **auto_apply 新开关**（默认关）——下载完成即自动安装并重启，会话进行中推迟到 `stop_session` 出口应用（不打断共享/观看）；④ 下载自动重试（4 次尝试、退避 30/90/240s、600s 封顶，每步写 updater.log）；⑤ **用户数据保留**——UPDATE_BAT 替换行去 `/MIR` 改 `/E /XD backup logs tmp /XF config.json trust.json identity.key` 无删除复制（用户数据与程序同处 exe 应用根，镜像替换曾会摧毁全部配置/互信/身份/日志；用户数据名单升为 Rust 常量单一数据源注入）；⑥ **CRLF 归一化修复既有缺陷**——Rust 模板 LF-only 写出的 .bat 在 cmd.exe 下 goto/label 跳飞（e2e 实证备份/替换/事件全部静默丢失；原 UPDATE_BAT 同病，只因生产 e2e 从未跑过）；⑦ 更新日志补 retry/auto-apply 事件。
- **夹具 e2e 实证**（`target/updater-test/e2e/`）：替换路径九项全过（新 exe 生效/newfile.dll 落地/staging 误带配置不覆盖/trust+identity+oldfile 哈希不变/stray.log 不落地/用户目录存活/备份为替换前旧版/events 四阶段 ok）；回滚路径五项全过（staging 损坏模拟失败→`replace=failed`→`rollback=ok`→`relaunch=ok` 重启回滚后稳定版，用户数据零损伤）——robocopy `/E /XD /XF` 与 `/MIR+/XD /XF` 排除语义本平台实测确认。
- 全 workspace **222/222** 测试通过、clippy 零警告、release 冒烟通过。制品：`dist/hermitix-twin-v0.5.0-win64-portable.zip`（18,700,734 字节，sha256 `3efdf4bd…75280a7d`）+ `dist/hermitix-twin-v0.5.0-x64.msi`（14,709,388 字节，sha256 `ca90dfcd…c35f9e96`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {03E49C44-A0C3-459A-88AF-13EB5E717700} 存证 packaging/windows/product_code.txt），zip + MSI 双附件匿名下载复核 sha 一致；manifest latest=0.5.0。已知限制：1 分钟检查档 = 每分钟打一次 Gitee（默认 6h 无压力）；已配过 `update_interval_hours` 的老用户升级后周期回落默认（按不兼容旧代码纪律忽略旧键）。真人走查按《UI验收清单》D66–D71；详见《交接-自动更新全功能-v0.5.0》与《交接-CSD修复与状态栏恒显-v0.4.9》。

**v0.4.8 已上线（Gitee Release id 1391834，按策略已被 v0.5.0 取代：tag 保留，制品记录见 dist/releases/v0.4.8.md）**：**显式色板系统与主题切换**——把用户原始需求「配色与布局重新设计」中始终未落地的配色部分真正执行完（v0.4.2 只交付了 `alpha(currentColor,…)` 灰度令牌、v0.4.4 补做了布局；取证链见交接文档 §3.1）。以交互稿 `outputs/hermitix-twin-hifi/hifi.css` 4 套主题 token 为数据源，推导并固化 **8 套 WCAG AA 色板**（4 主题 × 亮/暗：SaaS 靛蓝 / 移动绿 / 商务红 / 品牌紫罗兰），运行时按「主题选择 × 系统亮暗」物化为 GTK CSS（GTK4 无 prefers-color-scheme/自定义属性，provider remove+add 替换为唯一可靠机制）：窗口/卡面/描边/状态胶囊/侧边栏/观看控制条/沉浸退出条全部显式换色；品牌色落主按钮（suggested 三态：常态 btn_bg→hover 变亮→active 回落基准）与导航选中态（brand_50 底 + 左缘 3px 零抖动指示条）；语义色落在线行绿/错误行红/destructive 红底/日志 error-warn-info-debug 四级（TextTag 随主题整表刷新）。设置页「常规」卡新增**主题选择器**（跟随系统默认 + 4 套显式，即时生效、config 持久化、`ThemeChoice` serde 缺省 Auto 向后兼容旧配置）。88 项 WCAG 校验 0 失败（正文/语义色 ≥4.5、按钮 ≥4.5、选中可读 ≥4.5、焦点环 ≥3.0；亮板按钮白字不足下沉深档、暗板按钮亮底暗字）。全 workspace **216/216** 测试通过（5 新增）、clippy 零警告、release 冒烟通过（stderr 仅 2 条已知基线 measure 告警）。制品：`dist/hermitix-twin-v0.4.8-win64-portable.zip`（16,148,522 字节，sha256 `2d6c4850…0e6d0b1`）+ `dist/hermitix-twin-v0.4.8-x64.msi`（12,558,336 字节，sha256 `718a42f5…0ce6e0`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {787EAECC-CFD9-4FFC-B825-57BE461CFF15} 存证 packaging/windows/product_code.txt），zip + MSI 双附件匿名下载复核 sha 一致；manifest latest=0.4.8。按「只保留最新版制品」策略，v0.4.7 Release（id 1391289）已移除（tag 保留）。已知限制：运行中切换系统亮暗不感知（需重启/重选主题）。真人走查按《UI验收清单》D65；详见《交接-显式色板与主题切换-v0.4.8》。

**v0.4.7 已上线（Gitee Release id 1391289，按策略已被 v0.4.8 取代：tag 保留，制品记录见 dist/releases/v0.4.7.md）**：界面文字可读性重做 + 登录引导卡窄窗口适配 + 两个主机可用性缺陷修复。**可读性**（用户实机反馈「看不清」）：辅助小字/状态行 12px→13px、opacity 阶梯上调（辅助 0.88 / 状态 0.92 / legacy 0.75 / 等宽地址 0.95）、新增 window 级 CJK 字体栈（Segoe UI→雅黑）、错误红改主题感知换色（GTK4 CSS 无 prefers-color-scheme，运行时探针窗口前景亮度后单条覆盖）——WCAG 取证：辅助 4.89/6.10→8.41/8.59、legacy 3.24/4.48→5.69/6.76（亮主题 FAIL→PASS）、错误红暗主题 2.80:1→5.6:1，全部 AA。**引导卡**：固定 540px→250ms 门控轮询自适应（窄窗不裁剪登录表单、宽窗 540 封顶；connect_size_allocate 在 gtk4 0.11 不可连、CSS 无 max-width，轮询是该约束下唯一字面量手段）。**主机可用性**：① accept 容忍瞬态 ICMP 连接重置（客户端异常断线后内核排入的回执旧代码误判致命，一次掉线即令主机停止服务、后续全员连不上）；② 客户端回环目标不再抢绑主机同端口（自环 HELLO 误判「非法握手响应」，同机双实例约 60% 偶现失败）。全 workspace **211/211** 测试通过（2 新增回归单测）、clippy 零警告、集成测试 8 轮复跑零偶发、release 冒烟通过。制品：`dist/hermitix-twin-v0.4.7-win64-portable.zip`（16,139,278 字节，sha256 `de535a23…5cbb9c3`）+ `dist/hermitix-twin-v0.4.7-x64.msi`（12,566,528 字节，sha256 `d59a4a4c…a7a335d`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {8BA9BD8C-974F-4109-A5EB-8EB6E6AA9B22} 存证 packaging/windows/product_code.txt），zip + MSI 双附件匿名下载复核 sha 一致；manifest latest=0.4.7。按「只保留最新版制品」策略，v0.4.6 Release（id 1390660）已移除（tag 保留）。真人走查按《UI验收清单》D62/D63/D64 + D56–D58/D38/D59/D60/D61 回归；详见《交接-界面可读性与登录引导卡适配-v0.4.7》。

**v0.4.6 已上线（Gitee Release id 1390660，按策略已被 v0.4.7 取代：tag 保留，制品记录见 dist/releases/v0.4.6.md）**：v0.4.5 冒烟 Gtk measure 告警微修——`refresh_devices` 每 3s 无条件 `set_text`（文本未变也重量排）是冒烟期 7 行告警（0×0 预测量级联 4 条 + min/natural 不一致对）的来源；为 `ra_disc_status` / `ra_dev_count` 加变更守卫后，同环境冒烟降为 2 行/2 事件（剩余=启动级联残留 1 条【v0.4.4 同款既有】+ 状态行 1→3 行真实文本切换 1 条）。**本版 = v0.4.5 全部内容 + 该微修**（界面文案修订 22 条 + 纯自动发现选主，见下条）。零功能变化；全 workspace **209/209** 测试通过、clippy 零警告、release 冒烟通过。制品：`dist/hermitix-twin-v0.4.6-win64-portable.zip`（16,134,180 字节，sha256 `08cf42e9…b837447`）+ `dist/hermitix-twin-v0.4.6-x64.msi`（12,541,952 字节，sha256 `7f1f54e2…1e53672`）。

**v0.4.5 已上线（Gitee Release id 1390532，2026-12-01 当日上线、按策略已被 v0.4.6 取代：tag 保留，制品记录见 dist/releases/v0.4.5.md）**：界面文案修订 + 选主流程改纯自动发现（详见下条与《交接-UI文案修复-v0.4.4.md》《交接-自动发现选主-v0.4.4.md》）；冒烟中发现并修复了发现状态行反复重量排引发的 Gtk measure 告警增量（变更守卫，随 v0.4.6 上线，见上条与《交接-v0.4.5发版-v0.4.6告警微修.md》）。

**v0.4.4 已上线（Gitee Release id 1389949，按策略已被 v0.4.5 取代：tag 保留，制品记录见 dist/releases/v0.4.4.md）**：界面**布局重设计补做**——v0.4.2 视觉重设计只落地了配色/字体/节奏令牌，「布局与交互不变」导致布局半边始终未执行（追责与范围见《交接-UI布局重设计-v0.4.4》）。本次交付：分区卡系统（`section_card`：表面色 0.05 + 描边 0.12 + 圆角 12 + 16/20 padding，标题行 + 内容区两容器）+ 页头体系（`page_header`：页题 20px/700 + 副题 12px，远程协助/设备/设置三页统一）+ 远程协助页头部重组（共享开关与「远程协助他人」设备计数/打开按钮移入卡片标题行右置）+ 设备页两张卡片化 + 设置页重组为六张分区卡片（新增「主机推流（视频）」节标题，原挂在「自动更新」节下的采集/分辨率/帧率/画质/码率/GOP 归位）+ 侧边栏品牌头（图标 + 名称 + 版本号）+ 观看页控制条表面化（watch-bar）+ 顶栏状态 pill（status-chip）。全部**功能入口、控件引用、信号与保存逻辑零改动**。附带**启动 Gtk measure 告警清理**（根因：窗口映射前 0×0 预测量级联中 GtkPaned 以 for_size=0 测量 start_child；修复：侧边栏 ScrolledWindow + start_child 延后挂载；启动告警 6~9 条 → release 下 0 条，详见《交接-启动GTK告警清理》）与全量代码走查第二轮（约 23,590 行 / 14 crate / 60 src 文件，生产路径 unwrap/panic 零新增）。全 workspace **208/208** 测试通过、clippy 零警告、release exe 冒烟通过（零其他 Gtk-WARNING、真实配置目录零污染）。制品：`dist/hermitix-twin-v0.4.4-win64-portable.zip`（16,132,943 字节，sha256 `de989609…9f1e2cf`）+ `dist/hermitix-twin-v0.4.4-x64.msi`（12,554,240 字节，sha256 `6f1e77f4…55f620fd`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {2ABB1D35-C12B-44C8-AB73-468E7D4B1FB9} 存证 packaging/windows/product_code.txt），zip + MSI 双附件匿名下载复核 sha 一致；manifest latest=0.4.4。按「只保留最新版制品」策略，v0.4.3 Release（id 1389553）已移除（tag 保留）。真人走查按《UI验收清单》D59（亮暗双主题 + 功能回归 D40–D58）。

**v0.4.2 已上线（Gitee Release id 1388424，按策略已被 v0.4.3 取代：tag 保留，制品记录见 dist/releases/v0.4.2.md）**：H.264 GOP 优化（默认约 1 秒关键帧，设置页可选每帧 IDR / 约 1 秒 / 约 2 秒 / 约 3 秒）+ 设备页互信设备删除（两步确认）+ 界面视觉样式重设计（设计令牌体系，布局与交互不变）；新版工具链 clippy 全仓清零、性能基线刷新（60 样本/场景）、全 workspace 193/193 测试通过、release exe 冒烟通过。制品：`dist/hermitix-twin-v0.4.2-win64-portable.zip`（16,118,649 bytes，SHA-256 `a40552bc05238897b0ad8c796f76bce8afd8a5a7d7900a81fd3018942b4deb93`）+ `dist/hermitix-twin-v0.4.2-x64.msi`（12,533,760 bytes，SHA-256 `6ce7d43d250aa1c7632381e0d9dceaae54d2bb623aef2db67535ff400293866c`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {70E4BE4A-AC31-4528-BC8D-582385FDE288} 存证 packaging/windows/product_code.txt）；manifest latest=0.4.2。

**v0.4.3 已上线**：设备互信机制 Phase 1（长期身份 identity.key + 互信信任库三级 + 免 PIN 快速通道 hxp-v1t 标签组 + TRUST_OK 令牌往返 + 撤销/轮换 RePair 文案），修「配对后重连仍报配对码不匹配」登录根因（G-1~G-4 全链闭环，设计文档 v1.1）。全 workspace **208/208** 测试通过、clippy 零警告；zip（16,130,041 字节，sha256 `ac34e590…1391445`）+ MSI（12,546,048 字节，sha256 `b383a605…e0ddd`，ProductCode {FDAE8A53-6472-4445-BC05-5867C89AED5D}）双附件已上 Gitee Release（id 1389553，匿名复核 sha 一致）；manifest latest=0.4.3。**Gitee Release 策略（用户裁决 2026-11-30）**：只保留最新版本制品——v0.2.7/v0.2.8 等全部旧 Release 已移除（tag 保留），客户端「检查更新」从 manifest 获取最新版不受影响。

PC 端可玩闭环与可选安装位置的 MSI 已交付。**v0.2.8 已上线**（Gitee Release id 1381981，附件便携 zip 15,950,959B / SHA-256 `ddbf391a29f36ada577584695fb43b3129d551e3cf2dbd608aa4da4395c1c925` + MSI 12,390,400B，匿名下载复核一致；该 Release 已于 2026-11-30 按「只保留最新版制品」用户裁决移除，tag v0.2.8 保留）：绿色便携版解压 `hermitix-twin-0.2.8-win64/` 双击即用；manifest 已前推 `latest=0.2.8`，v0.2.7 客户端将在下一检查周期收到升级。v0.2.8 新增：Windows 单窗口修复（`windows_subsystem` + logsink 内存日志面板）、**观看中断线自动重连**（1s→8s 退避，确定性错误/手动断开不重连）、**多显示器捕获选择**（设置页下拉，CPU/DXGI 输出索引贯通）。全 workspace 130/130 测试通过。**MSI 未签名**（SmartScreen 提示属预期，RK-05 待证书）；物理双机 GTK 页面、Tier1 D3D-aware 实体 GPU 通路、远端按键注入仍须按《UI验收清单》人工验收。

**v0.3.1 代码已就绪（未发版）**：在 v0.3.0 三项修复基础上，修复现场三项报障——
1. **关闭按钮最小化到系统托盘（通知区域小图标）**：关闭后窗口隐藏、任务栏无条目，通知区域保留 Hermitix 图标；左键/双击/右键菜单（显示主窗口/退出）恢复，设置页可关（关后退化任务栏最小化）；
2. **GPU 异常回退治理**（现场 0x80070005 定位产物）：启动即自检运行环境（本地控制台 / RDP 远程 / 锁屏/安全桌面）；GPU 失败区分为**环境性**（RDP/锁屏/驱动重置——CPU 兜底并 2s→30s 指数退避后台自动重试，恢复即切回 GPU）与**永久性**（不再自动重试）；静止桌面不再误判故障回退（编码器卡死判定改为「有帧无输出」）；
3. **远程连接流程重设计 + 前置条件自动处理设计**（docs/研发实施/远程连接与桌面会话设计.md、前置条件自动处理设计.md）：判定 RDP 不可用前优先桌面模式登录，分级降级 + 引导续跑。
全 workspace 测试通过（见当轮提交）；新制品待生成（见《UI验收清单》制品记录）。

**v0.3.2 代码已就绪（未发版）**：在 v0.3.1 基础上修复三项现场问题——
1. **C 盘禁写路径治理**（用户裁决「不应该有文件输出到 C 盘，日志等临时输出应该只在自己的目录下」）：`hermitix_core::paths` 唯一路径总闸——配置/信任库/滚动日志/更新暂存/备份/更新历史/托盘图标临时文件全部收敛到应用自身目录（exe 同级；`HERMITIX_DATA_DIR` 可覆盖；不可写降级不落盘，绝不回退 C 盘路径）；旧 `~/.config/hermitix-twin/` 与 `%LOCALAPPDATA%/HermitixTwin/` 一次性复制迁移（不删旧文件）；
2. **GPU 命中虚拟显示适配器致纯色**（v0.3.1 后「本机预览也是纯色」的续因，现场定位：本机装有向日葵/AweSun IDD 虚拟显示驱动，命中虚拟显卡时 DXGI 帧正常到达但全是纯色且不报错）：适配器枚举标注桌面输出/主屏归属，`gpu_adapter_plan` 裁决——所选无桌面输出时自动改走主屏显卡并播报，硬失败按序改试其他适配器再回退 CPU；设置页下拉显式标注并默认选主屏适配器；
3. **GPU 路径周期性纯色质检 + UI 消息泵帧合并**：每 2s 借一帧 staging 只读采样，连续 2s 纯色告警（与 CPU 路径对称）；观看态 60fps×数 MB/帧不再无界积压（用户主机内存不足重启事故的内存治理项）。
全 workspace **149/149** 测试通过（新增 6 个 `gpu_adapter_plan` 裁决单测）；制品已生成：`dist/hermitix-twin-v0.3.2-win64-portable.zip`（16,014,071 bytes，SHA-256 `930d901e…f255c6`）+ `dist/hermitix-twin-v0.3.2-x64.msi`（12,443,648 bytes，未签名），Gitee Release 附件上传待 `GITEE_TOKEN`（tag `v0.3.2` 与 main 已推送，manifest `latest=0.3.2`）；验收按《UI验收清单》D26/D27。

**v0.3.3 代码已就绪（未发版）**：在 v0.3.2 基础上，把「选中正确 GPU」从启发式升级为证据驱动三层闭环（详见上方 v0.3.3 条目）：虚拟显示驱动名称识别（IDD/IddBox/Oray/ToDesk/Parsec/spacedesk/usbmmidd 等，即使带桌面输出也不可选）→ 启动试采验证（每候选 ≤6 帧、全纯色即失败换下一个，本会话禁选表去重）→ 运行期连续纯色 8s 自动改选；本机预览纯色即时给出「远控会话/锁屏/UAC 导致合成器只输出纯色」的可诊断说明，捕获启动状态行附会话环境。本机实证：非远控时段仅两块物理 NVIDIA 适配器（#0 主屏、真实桌面 12/12 次试采非纯色），IDD 适配器仅向日葵远控会话建立时动态出现——印证 v0.3.2 输出级探测在激活态 IDD 前失效、且本机预览走 CPU/GDI 路径不经 GPU 裁决。全 workspace **155/155** 测试通过（新增 4 个适配器裁决 + 3 个试采/改选策略单测）；制品待生成（见《UI验收清单》制品记录）；验收按 D26/D27（v0.3.2）与 D28/D29（v0.3.3 新增）。

**v0.3.5 制品已就绪（tag v0.3.5 已推，Release 附件上传待 GITEE_TOKEN）**：观看沉浸模式（全屏/无边框窗口，F11/ESC/☰ 切换，离页自动还原，连接后自动进入设置项）+ 更新 404 报障可读化（describe_http_failure 中文映射 + 下载预检 + 打开发布页按钮）+ ☰ 菜单按钮视觉优化。全 workspace **161/161** 测试通过（新增 3 单测）。制品：`dist/hermitix-twin-v0.3.5-win64-portable.zip`（16,032,378 bytes，SHA-256 `54cf4cc2f69e94b1fc2f928a9269e66542605b67cef512c80afe6eccfe93f72d`）+ `dist/hermitix-twin-v0.3.5-x64.msi`（12,451,840 bytes，SHA-256 `449d00c4765c98292344dcdef170ae1f3348aad0ad4652dcdeded2ea43a01a80`，未签名，RK-05 待证书；存储清理期异常后按同一 release exe 重建，zip 内 exe 与原构建逐字节一致，重建留档见《UI验收清单》制品记录）；manifest latest=0.3.5；GTK 交互按《UI验收清单》D33/D34/D35 真人走查。**M4-A 协议层已落地**（ACK 尾部会话状态字节：Host 回报 控制台/RDP/安全桌面/未知，客户端据此引导；旧主机 41 字节 ACK 向后兼容），runtime/UI 引导卡片（M4-B）开发中。

**v0.3.6 开发中（代码已提交，制品待生成）**：M4-B 登录引导卡片（主机锁屏/RDP 冻屏时客户端弹引导卡而非静默纯色）+ M4-C 凭证登录 MVP（Moonlight 式：引导卡输入主机账号口令 → AEAD 通道送主机 LogonUserW 校验 → tscon 尽力回控制台 → 回执 Accepted/WrongCredential/Unsupported；口令不落盘不进日志）+ 默认界面 Moonlight 化（启动即主机库页；「作为服务端投屏」改设置菜单开关）。全 workspace **170/170**（新增 4 单测：凭证流往返/方向隔离 ×2 + 凭证校验 1326 映射 + 引导卡凭证入口）；GTK 层交互按《UI验收清单》D36/D37/D38 真人走查；M4-D（冻屏检测呈现）仍在设计态。

**v0.3.4 代码已就绪（未发版）**：修复 v0.3.3 交付后仍然纯色的实锤根因——GPU VideoProcessor 空源矩形（详见上方 v0.3.4 条目）。其一，`GpuConverter::convert()` 的 VP 源矩形曾为 `RECT{0,0,0,0}`，D3D11 语义为空矩形、Blt 不渲染、输出整帧被 VP 背景色填充（常量，均值恒 216.5），导致 Tier2 编码链与本机预览（共用 NV12→BGRA 链）全纯色，而 DXGI 原始桌面帧正常、v0.3.3 的纯色质检（只读原始 BGRA）完全失明——三大症状一个根因；现 `full_source_rect()` 显式全图 + 3 个防回归单测。其二，运行期纯色质检升级为**双链采样**：内容链（VP→NV12→BGRA 回读）为权威、原始 BGRA 归因，新增「GPU 转换链输出纯色——转换器异常」告警文案。其三，现场取证固化为 `examples/pure_probe.rs`（DXGI/GDI/Tier2 三链逐帧 U/k 判决），本机实证修复前 `t2:UUUUUUUU`（均值恒 216.5）→ 修复后 `t2:Ukkkkkkkk`，**Tier2（VP 真实通路）端到端正确性首验通过**。全 workspace **158/158** 测试通过（hermitix-capture 新增 3 个源矩形防回归）；制品待生成（见《UI验收清单》制品记录）；验收在 D27/D28 语境下按 D32（Tier2 双机实测：主机预览 + 客户端画面 + 转换链纯色告警可触发）。

**v0.3.7 制品已就绪（tag v0.3.7 已推，Release 附件上传待 GITEE_TOKEN）**：向日葵式首屏整体改版（用户需求「布局设计成类似这种」）——左侧导航（远程协助/设备/投屏·副屏/设置）+ 远程协助双卡页（「远程协助本机」开关/识别码/配对码大字 +「远程协助他人」识别码/配对码/连接/远程桌面·远程文件单选）+ 设备页（发现列表选中回填并跳回）。导航与设备选中均设防重入守卫（设备页停留期间定时刷新不弹页）；停止共享两入口同步复位双区状态。附带的实现完整性打磨：修复 display.rs CCD 拓扑回读真值 bug（match 绑定恒真 → `current_topology` 永远返回 Duplicate，改常量比较）；清理全 workspace 存量 warning（examples 死变量、未用依赖 hermitix-core/hermitix-input 的 tracing 与 windows 归位 dev-dependencies、3 处死代码收敛）——`cargo build --all-targets` 零警告。全 workspace **180/180** 测试通过（1 项 live 网络测试按设计 ignored）；release exe 启动冒烟通过（主窗口标题正常）。制品：`dist/hermitix-twin-v0.3.7-win64-portable.zip`（16,086,701 bytes，SHA-256 `0182cbca2cf304b19761120e6823954a535b2dde584b15014a20e404c05c04f5`）+ `dist/hermitix-twin-v0.3.7-x64.msi`（12,533,760 bytes，SHA-256 `96acc8adc7e2bb2b8d0b298dc64168aa7ae17df911698db1cbb7fbf400937a3d`，未签名，RK-05 待证书；ProductCode 存证 packaging/windows/product_code.txt）；manifest latest=0.3.7；GTK 层交互按《UI验收清单》D39～D42 真人走查（向日葵式首屏为全新交互，自动测试不覆盖）。

**v0.4.1 制品已就绪（tag v0.4.1 已推，Release 附件上传待 GITEE_TOKEN）**：清晰度与卡顿修复（用户反馈「解决下清晰度和卡顿问题」）——默认输出 1280 宽降采样改为原生分辨率（清晰度主因）、CPU 缩放最近邻改双线性、默认帧率 20→30 fps（卡顿）、默认画质 72→80；附带修复手动断开后客户端在途帧竞态。全 workspace 190/190 测试通过、零警告、release exe 启动冒烟通过。制品：`dist/hermitix-twin-v0.4.1-win64-portable.zip`（16,113,531 bytes，SHA-256 `5d0e5cb796ad88ac6b49c054de18469c7b5abb4596a93ad350eb3f9a1dadd4d1`）+ `dist/hermitix-twin-v0.4.1-x64.msi`（12,521,472 bytes，SHA-256 `3e7d6e21e96133785090d56d62395cf39f49098f7d1a3c4f924b2ecedf61d622`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {78EEB2F9-67AB-482E-AADC-C9DE70237D84} 存证 packaging/windows/product_code.txt）；manifest latest=0.4.1。

**git 历史手术已完成（2026-11-30，用户裁决「阶段 3」）**：经镜像备份后用 git-filter-repo 一次性重写全部历史——① 从 96 个提交中移除曾被误入库的 `dist/releases/hermitix-twin-v0.2.7-win64-portable.zip`（14.9 MB，仓库 pack 主体；本地副本保留在 `dist/archive/` 与 `dist/releases/`，SHA-256 `7c0745d6…` 与此前记录一致）；② 18 个旧 `spinach` 署名提交（作者/提交者双字段）统一为 `aspinacher <aspinacher@qq.com>`（现 96/96 全量一致，中文名约定见提交 85002af 起的现行身份）。**所有旧 SHA（含 12 个 tag 指向）已作废**，新旧映射完整存档于 `docs/研发实施/git历史重写记录-2026-11-30.md` 及随附 commit-map/ref-map；重写后提交数不变（96）、工作树内容与原 HEAD 仅差该 zip 一项、12 个 tag 全部平移保留、190/190 测试不受影响（内容零改动）。远端 gitee 的 main 与 12 个 tag 已强推送覆盖；此前基于旧 SHA 的 issue/外链需按映射表换算。

**v0.4.0 制品已就绪（tag v0.4.0 已推，Release 附件上传待 GITEE_TOKEN）**：UI 四页重构（远程协助/设备/设置/观看；主机功能收敛进远程协助页，投屏副屏页与 ☰ 菜单移除）+ 配对码 30s 自动轮换/手动刷新 + 互信设备点击直连 + 三类发现刷新防抖 + 设备名空值兜底 + HT_TEST_PORT 端口钩子。全 workspace 189/189 测试通过、零警告、启动冒烟通过。制品：`dist/hermitix-twin-v0.4.0-win64-portable.zip`（16,112,848 bytes，SHA-256 `171fbe32f06d255f4b0a8789bcd47dde7aacd4a3ad15b0504d442703d5a7846f`）+ `dist/hermitix-twin-v0.4.0-x64.msi`（12,554,240 bytes，SHA-256 `149d173f37ef8941ccaa0e451e87a9af0854b09a946142bf710286055d3d8f32`，per-user、可选安装位置、未签名 RK-05 待证书；ProductCode {2D6DB3EF-9714-405D-A6C5-BD8158B72CFC} 存证 packaging/windows/product_code.txt）；manifest latest=0.4.0。GTK 层交互按《UI验收清单》D43～D50 真人走查。

**v0.3.1 现场报障修复**（用户实测反馈，RDP 会话现场复现根因）：
1. **推流画面纯色背景**：根因是远程会话下 DXGI 桌面复制不可用——实测两种形态：初始化即失败（`0x8000FFFF` 灾难性故障），或初始化成功但持续输出纯色帧且**不报错**（RDP 客户端最小化/冻屏时合成器只给纯色）。修复：远程会话一律自动改走 CPU(GDI) 采集并明确播报；`0x8000FFFF` 归入环境性失败（CPU 兜底 + 后台退避重试，回控制台即恢复）；CPU 路径每帧零成本做纯色识别，连续 2s 纯色在状态栏/日志告警；客户端连续 3s 收到纯色画面时在观看页给出提示。
2. **状态栏日志区域异常/缺失**：Paned 折叠态在真实窗口会把底部区域挤到低于最小高度（"Allocation height too small" 实证）。随上述「完全隐藏」重设计消除；高度换算改按 sash 位置实时计算并钳到 GTK max_position。
3. **Moonlight 式「先登录对方主机」能力缺失**：列入 M4 设计（见《远程连接与桌面会话设计.md》§12 远程登录主机 MVP 分期：握手期会话状态探测 → 客户端凭证输入 → 主机自动登录/引导）。
