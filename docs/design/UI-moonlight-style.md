# UI-Moonlight 风格设计规范（P10·三套界面统一）· v2 实证修订

> **v2（2026-12-17）**：v1 凭记忆起草；v2 基于联网实证调研修订（来源与受阻记录见 §7）。重大修正：强调色蓝→紫（实测）、两级导航结构明确、流化统计改可开关默认关、配对方向差异记录在案、设置胶囊分段标记适用条件。网格形态细节与现版精确色值=待验证（图像源全被网络阻断，仅获老版本低清图）。
> **v3（2026-12-17，用户裁决）**：「整个界面都是黑色的看着太难受了，需要默认更舒服的颜色，设置里支持切换」——亮暗双板+设置切换；**默认=浅色（柔和暖白低眩光）**，暗板=v2 值保留，可切/跟随系统；§0「浅色主题非目标」与 §1「仅深色」作废；ThemeChoice 语义改 Light/Dark/Auto（旧色族值 serde 别名迁移）。

## 0. 定位与原则
- 目标：twin 桌面版（GTK4/Rust）、macOS 壳（AppKit/Swift）、Android 壳（View/XML）三套界面统一「Moonlight 风格」设计语言。
- 原则：深色优先；内容（视频流）为王、chrome 极少化；磁贴式浏览；全屏优先流化；动效克制（≤150ms）。
- 非目标：游戏封面自动抓取（目录仅用户配置图）；功能删减（三套现有入口全部保留）。~~浅色主题（v1 不做）~~ **v3 反转：亮暗双板+设置切换，默认=浅色（用户裁决 2026-12-17：全黑看着难受）。**

## 0.5 实证事实清单（带来源，v2 新增）
- **F1 配对流程**：客户端显示 PIN → 用户在**主机侧**输入（Sunshine Pin 页）；配对一次后客户端身份持久（此后免 PIN）〔官方 wiki Setup-Guide 原文〕。
- **F2 两级导航**：Select Host（PC 列表）→ 该 PC 的游戏/应用列表〔real-1/2 + pcsoft-1 交叉，iOS/Android 老版一致〕。
- **F3 主机条目形态**：显示器图标+名称在图标下方+锁形（已配对）/加号（添加）glyph；无卡片底、无封面图〔同 F2 源〕。
- **F4 深色面板实测**：bg≈#1C1C1E；选中态=紫罗兰 #8B7CF6+白字；未选中胶囊 #3A3A3C+浅灰字；滑杆=灰细轨+白圆钮〔real-2 像素实测〕。老 Holo 时代：#555 底+#A2A2A2 顶栏+Holo 蓝 #408AC7（仅 Settings 链接）〔pcsoft-1〕→ 强调色演进：蓝→紫。
- **F5 设置结构**：纵向分组+**胶囊形分段按钮**（Resolution 360/720/1080p、Frame Rate 30/60 FPS、Bitrate 滑杆 10.0 Mbps、On-Screen Controls Off/Auto/Simple/Full、Optimize Game Settings、Multi-Controller Mode）〔real-2 逐字〕。
- **F6 串流页**：全幅视频+半透明白色单色触控层（肩键徽章/ABXY 菱形/摇杆圆/Select chip）；**无强调色**；无 App chrome；控件按拇指热区〔real-3〕。触控层为可选项（On-Screen Controls 设置项佐证）。
- **F7 版本演进**：老 iOS=浅顶栏+灰底（#d4d4d6 系）；新版=全暗主题〔real-1/2 审图注〕→ 全暗方向正确。
- **F8 主机生态**：Sunshine（推荐）/ GeForce Experience（NVIDIA 已弃）/ Wolf〔官网〕。

## 1. 色板（仅深色）· v2 修订
| 角色 | v1 | **v2** | 说明 |
|---|---|---|---|
| bg | #141414 | #141414（不变） | F4 实测 #1C1C1E——差极小，避免三套全量改动；差异记录在案 |
| surface | #1F1F1F | #1F1F1F（不变） | 无冲突实测 |
| elevated | #2A2A2A | #2A2A2A（不变） | F4 未选中胶囊 #3A3A3C 为近似深灰，语义不同（那是胶囊底），不改 |
| **accent** | #4C8DFF 蓝 | **#8B7CF6 紫** | **F4 实测选中态**——v1 蓝色为凭记忆错误，本次修正的核心 |
| **accent-dim** | #2F5FCC | **#6E5FD0** | accent 加深紫（按下态）；推导值，待 V2 校准 |
| text | #F2F2F2 | 不变 | — |
| text2 | #9E9E9E | 不变 | — |
| danger | #E5534B | 不变 | — |
| success | #57AB5A | 不变 | — |
| warn | #D9A03C | 不变 | — |
- 对比度：text/bg ≥ 4.5:1；accent 只用于可交互元素/选中态，不大面积铺底（F4 佐证：Moonlight 选中态才用紫）。

### 1.1 浅色板（v3 新增·默认·「舒服」裁决）
- 基调=柔和暖白低眩光（避免纯白刺眼）：bg #F7F6F3 / bg_subtle #EFEEEA / surface_2 #FFFFFF（卡片）/ surface_3 #ECEBE7（hover/选中底）/ border #E3E1DB、border_strong #D5D2CA / text #1F1E1C、text2 #6B6862。
- accent 不变（品牌一致）：accent #8B7CF6 仅限大元素/选中底；**文字级 accent=#6354C9**（链接/焦点文字，白底≥4.5:1）；accent-dim #6E5FD0（按下）；brand_50 选中底=#EEEBFC。
- danger/success/warn 同 hue 加深一档（白底对比）：danger #CC3E37（2026-12-17 校准：旧 #D9433B 白底 4.36/#F7F6F3 底 4.03 不过门→新值 4.87/4.51、三端同值）、success #4A9B52、warn #B8862E——校准以 WCAG AA 门为准（正文 ≥4.5:1、大元素 ≥3:1）。
- 暗板=v2 表值原样保留（可切换；旧浅色板 #f4f6fb/#ececfb 系已死、不得复活——palette_is_dark_only 的哨兵精神保留为「旧板不得回流」断言）。

### 1.2 主题选择（v3）
- 设置页主题行=三态分段：**浅色（默认）/ 深色 / 跟随系统**；ThemeChoice 语义改 {Light, Dark, Auto}，旧色族值（saas/mobile/commerce/brand）serde 别名迁移 auto。
- 切换=即时全 UI 物化（twin=apply_theme 恢复生效+Palette.dark 字段启用消费；壳=appearance/主题资源切换），选择持久化。

## 2. 字体（v1 不变）
- 系统字体（GTK Sans / AppKit systemFont / Android sans-serif）。H1 22 semi-bold；卡片标题 15-16 medium；正文 13-14；辅助 11-12。PIN 输入 24-28 等宽+字距。

## 3. 布局语言 · v2 修订
### 3.0 导航结构（v2 新增，F2）
- **两级**：一级=主机列表（Select Host 层）；二级=该主机的应用/游戏网格（含「桌面」入口=现有串流行为）。
- v1 首页主机磁贴=一级层的实现。**裁决 R1**：主机条目保留卡片形态（v1 已交付），不改 Moonlight 裸图标+名称（F3）——桌面惯例+状态点信息密度更高；差异记录在案。
- 二级=②e 应用网格（新页面，形态见 §3.1 AppTile）。
### 3.1 浏览页
- HostTile：卡片形态保留（R1）；hover/选中=elevated 底+2px **accent（紫）**描边；状态点不变。
- AppTile（②e）：默认=**横版封面磁贴+名称下方**（网格列数自适应 2-6、radius 14、间距 12-16 沿用 v1）；无图=首字母占位砖（accent-dim 紫底）；运行中=success 点徽标。**磁贴比例/列数/名称位置=待验证 V1**（默认值为推导，真机/用户素材校准）。
- **视图切换（v2.1，用户要求 2026-12-17）**：设备列表页（首页主机列表）支持**平铺 ⇄ 列表**切换，**默认=平铺**；入口=页头右侧（与刷新控件同行），两态分段（网格/列表图标）；列表模式=行式（状态点+名称+地址小字+入口），信息密度优先；选择持久化（twin=core config 字段，壳=各自本地持久机制，语义一致）；三套适用（twin 首页/Android 首页/macOS 主机页）。
### 3.2 流化页
- 全屏优先+chrome 3s 自动隐藏（保留——与 F6「干净视频」原则方向一致：无鼠标=无 chrome）。
- **v2 修订**：顶栏统计行（fps/字节率/epoch）**默认关**，设置面板加「显示统计」开关（F6：Moonlight 默认无统计；性能覆盖=开关项）。底栏断开（danger 幽灵）+gear 保留。底纹 bg 88% 渐变不变。
- ESC 不绑退出（D1 裁决保留：esc 属主机键表）；Android 返回键可退出。
- 触控控制层（虚拟手柄，On-Screen Controls 族）=**backlog B2**（工作量大、v1 不做）。
### 3.3 配对（PIN）
- 现状保留：主机显示 6 位码 → 客户端居中卡片输入（v1 形态不变，确认钮/焦点环改 **accent 紫**）。
- **差异记录（F1）**：Moonlight=客户端显示 PIN→用户在主机侧输入+配对一次（身份持久）；我们=主机显示→客户端输入+每连接（临时身份）。差异根在**协议层**（密钥交换方向+身份持久化），非布局问题；反转=协议重设计+产品决策 → **backlog B1**（用户决策项，不现在做）。
### 3.4 设置 · v2 修订
- **F5 形态映射**：离散选项=胶囊形分段（选中=accent 紫底+白字、未选中=elevated 底+浅灰字）；连续量=滑杆（灰细轨+白圆钮）；布尔=开关（accent 紫）。
- **适用条件**：现有设置项无离散选项（音频=开关；角色下拉=twin 特有）——胶囊分段**待设置项扩充（B3，需协议 API：分辨率/帧率/码率）时落地**，v1.5 不做表面改动。
- 入口不变：twin 左图标轨（共享/观看/应用/设置）；壳=流化 overlay gear→模态面板。**2026-12-18 用户裁决（修订原「诊断并底」表述）**：设置页底部固定诊断区移除 → 降级为按需弹窗入口（设置页页头「诊断」按钮 → 弹窗承载原诊断内容：互信记录/防火墙放行/会话诊断/密钥轮换，功能零删减）；固定区不再占用屏幕。
- **主题行（v3 新增）**：主题=三态分段（浅色默认/深色/跟随系统），置「通用」组；三套一致（twin 设置页/macOS 设置面板/Android 设置对话框）。
### 3.5 状态与提示（v1 不变）
- 非模态 StatusPill：底部居中深色 pill（elevated 底+text），3-4s 自隐；错误驻留到下次操作。不用系统弹窗（OS 权限除外）。

### 3.6 背景图片（v3.1 新增，用户要求 2026-12-17「需要支持自定义背景图片」）
- 范围=首页/浏览页（设备列表页）背景；流化页=无（视频优先 §3.2）。
- 入口=设置「通用」组背景图片行：选择图片/清除两动作+状态显示；文件选择=平台原生对话框（twin GTK FileDialog / macOS NSOpenPanel / Android photo picker）。
- 存储=选中后**复制**入应用数据目录（home-background.* 原扩展名；原路径失效不影响；占用≈单图）；持久化=以文件存在为准（清除=删文件，无独立开关）。
- 渲染=首页根背景层图片 cover 语义（等比缩放填满、居中裁切）；可读性保护=图上覆半透明 scrim（浅色主题白 ~45%/深色主题黑 ~45%，agent 校准保证文字与卡片可读）；卡片/控件=既有 palette 色不变（图片只影响裸背景区）；亮暗双板共用同一图片（scrim 随主题）。
- 默认=无图片（现状 palette 背景，零回归）。
- 三套一致：twin/macOS/Android 同语义（入口/存储/渲染/保护）。
- 验收：选择→首页截图（图片在位+卡片可读）→清除→回 palette 背景；持久化复验（重启保留）。

## 4. 平台实现映射 · v2 增量
- **accent 紫化（三套）**：twin theme.rs CSS 变量 / Android colors.xml+drawables / macOS Theme.swift——色值级修改，结构不动。
- **统计开关（三套）**：overlay 统计行默认隐藏+设置面板开关项（twin 设置页/壳设置面板）。
- 胶囊分段/滑杆：待 B3 设置项扩充时按平台控件落地（macOS=NSSegmentedControl 系统原生即 F5 形态；GTK/Android=自定义 CSS/视图）。
- 其余映射同 v1（twin GTK4/Android View/macOS AppKit 盲写纪律）。

## 5. 阶段划分 · v2
- **一期（已交付，按 v1 验收）**：macOS 2fb8138 / twin 64fcbe2 / android 07226ef。
- **一期.5（v2 驱动修正波）**：accent 紫化（三套）+统计默认关可开关（三套）——色值级小改，按 UI 拆 agent 并行。
- **二期**：②a 目录存储 ✅8018095 / ②b list_apps ✅8088187 / ②c start_app+采集 ✅332cd1d / ②d 管理页 ✅a8e7b16 / **②e 三客户端 AppTile 网格（按 v2 §3.0 两级+§3.1 AppTile 默认形态，待 V1 校准）**。

## 6. 验收口径（v1 不变+v2 增量）
- 构建门：twin=cargo build+test+clippy+fmt；Android=assembleRelease+装机+screencap；macOS=盲写交用户首编。
- v2 修正波验收：三套截图复核（accent 紫+统计默认关）对照 §1/§3.2。
- 功能零回归清单同 v1。

## 7. 待验证清单 + 来源（v2 新增）
### 待验证
- **V1** App 网格磁贴形态（比例/封面布局/列数/名称位置）——默认=横版封面+名称下方；全部图像源被网络阻断（Google Play/Wikipedia/Wikiwand/Wayback/知乎/搜狗图/raw.githubusercontent/jsdelivr/moonlighti 均不可达；Apple 网页版被地区重定向；iTunes API 仅 3 张老版低清图且无网格页）。
- **V2** 现版（2024-2026）精确色值——现有图像源均为老版本（老 iOS/老 Android Holo 时代），色值为方向性修正；真机/用户素材校准。
- **V3** pair-once 现版流程细节（B1 前置调研）。
### 来源
- 官方 wiki：github.com/moonlight-stream/moonlight-docs/wiki/Setup-Guide（F1 配对流程）。
- App Store iTunes API（id=1000551566，trackName=Moonlight Game Streaming）截图 ×3：老 iOS Select Host（F2/F3）/设置深色面板（F4/F5 像素实测）/串流触控层（F6）——405×228 低清，定性+色值方向用。
- pcsoft.com.cn/soft/198588.html：老 Android Select Host（F3/F4 Holo 色值）。
- moonlight-stream.org（F8）；百度百科（背景佐证）。

## 8. Backlog（v2 新记）
- **B1** 持久身份/pair-once（协议重设计——产品决策项，用户表态前不做）。
- **B2** 触控控制层（On-Screen Controls 族：虚拟手柄/手势）。
- **B3** 设置项扩充（分辨率/帧率/码率——需协议 API；落地时同步 §3.4 胶囊分段/滑杆形态）。
- **B4** GPU 质量路径（既有 macos-plat 任务）。