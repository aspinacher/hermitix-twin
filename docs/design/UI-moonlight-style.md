# UI-Moonlight 风格设计规范（P10·三套界面统一）

## 0. 定位与原则
- 目标：twin 桌面版（GTK4/Rust）、macOS 壳（AppKit/Swift）、Android 壳（View/XML）三套界面统一「Moonlight 风格」设计语言。
- 原则：深色优先；内容（视频流）为王、chrome 极少化；磁贴式浏览；全屏优先流化；动效克制（≤150ms）。
- 非目标：浅色主题（v1 不做）；游戏封面自动抓取（二期目录仅用户配置图）；功能删减（三套现有入口全部保留）。

## 1. 色板（仅深色）
| 角色 | 值 | 用途 |
|---|---|---|
| bg | #141414 | 窗口/根背景 |
| surface | #1F1F1F | 卡片/面板 |
| elevated | #2A2A2A | hover/选中、overlay 底 |
| accent | #4C8DFF | 主按钮/选中/焦点环 |
| accent-dim | #2F5FCC | 按下态 |
| text | #F2F2F2 | 主文字 |
| text2 | #9E9E9E | 次文字 |
| danger | #E5534B | 断开/错误 |
| success | #57AB5A | 已连接/运行点 |
| warn | #D9A03C | 警告 |
- 对比度：text/bg ≥ 4.5:1；accent 只用于可交互元素，不大面积铺底。

## 2. 字体
- 系统字体（GTK 默认 Sans / AppKit systemFont / Android sans-serif）。
- H1 页标题 22 semi-bold；卡片标题 15-16 medium；正文 13-14 regular；辅助 11-12（text2）。
- PIN 输入：24-28 等宽数字、加字距。

## 3. 布局语言
### 3.1 浏览页（首页）
- 磁贴网格：圆角 radius=14，间距 12-16，列数自适应 2-6。
- HostTile：surface 底；主机名（卡片标题级）+ 状态点（success=在线 / accent=已连接 / text2=离线）+ 地址小字；hover/选中 = elevated 底 + 2px accent 描边。
- AppTile（二期）：封面图铺满（用户配置）；无图 = 首字母占位砖（accent-dim 底+大首字）；底部渐变 overlay+应用名；运行中 = success 点徽标。
### 3.2 流化页
- 全屏优先：视频占满窗口/屏幕；进入后 chrome 3s 自动隐藏。
- Overlay（鼠标移动/触摸显示、3s 隐）：顶=主机名+会话统计（fps/字节率/epoch 小字半透）；底=断开（danger 幽灵按钮）+设置 gear；底纹=bg 88% 不透明上下渐变。
- 退出=断开按钮（即确认、不再二次弹窗）；**ESC 不绑退出**——esc 属主机键表（InputBridge 已回传），绑定会砍远程 ESC 输入（D1 裁决 2026-12-17，macOS 壳已按此实现，规范侧认可）；Android 返回键可退出（系统键、不在主机键表、无此冲突）。
### 3.3 配对（PIN）
- 居中卡片对话框（surface、radius 16、宽 ≤360）：标题「输入配对码」+主机名+6 位输入框（等宽、自动前移）+确认（accent）/取消；错误=卡内 danger 小字，不用系统弹窗。
### 3.4 设置
- twin：左侧图标轨（共享/观看/应用/设置 4 项；诊断并入设置页底部）。壳：无常驻导航（设置入口=流化 overlay gear → 模态面板）。
- 设置项=分组卡片（surface），一行一项，开关用 accent。
### 3.5 状态与提示
- 非模态 StatusPill：底部居中深色 pill（elevated 底+text），3-4s 自隐；错误可驻留到下次操作。
- 不用系统级弹窗（OS 权限对话框除外）。

## 4. 平台实现映射
- twin（GTK4/Rust）：theme.rs CSS 全量重写（§1 色板做 CSS 变量）；页面按 §3 重构（ui/ pages+widgets：host 磁贴网格、流化 overlay 自动隐藏、配对居中卡）；图标轨替换现有侧栏；新增文案走既有 tr!/i18n 机制（zh-CN+en 双语）；ux_tests 同步更新（断言新结构、功能不缩水）。
- macOS（AppKit/Swift）：NSApp.appearance=dark；磁贴网格=自定义 NSView+layer（cornerRadius/border）；流化=现有视频区全屏+overlay（NSTrackingArea 鼠标显隐）；配对=居中卡片（child window/sheet）；PIN=NSTextField+数字 formatter。盲写纪律同现有壳（README 修订记录+首编清单增量）。
- Android（View/XML）：主题深色（windowBackground/statusBar=bg）；列表换 GridLayoutManager 磁贴网格；流化=现有视频区全屏+FrameLayout overlay 自动显隐；配对=DialogFragment 居中卡；状态=自定义 pill（v1 可暂留 Toast、记录取舍）。
- 通用：三套同一色板/同圆角/同磁贴结构；功能入口零删减。

## 5. 阶段划分
- 一期（本轮）：§1-§4 三套全落地（host 磁贴网格+全屏流化+配对卡+设置精简）；协议零改动。
- 二期（紧随）：AppTile 数据链路——主机侧自管应用目录（名称+exe 路径+封面配置，twin 设置页管理）+协议 list_apps/CaptureApp 命令+窗口采集（window_capture.rs PrintWindow 底子）+三客户端磁贴网格。一期验收后拆任务。

## 6. 验收口径
- 构建门：twin=cargo build+test+clippy+fmt 全绿；Android=gradlew assembleRelease+装机；macOS=盲写交用户首编（既有纪律）。
- 视觉：twin/Android 出截图（BitBlt/adb screencap）→ image 复核对照 §1-§3；macOS 用户真机。
- 功能零回归：共享本机/观看/设置/诊断（并入）/连接/配对/断开/音频开关/输入 全部可达。
