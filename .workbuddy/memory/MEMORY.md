# Hermitix Twin 项目记忆（长期）

## 项目定位
- 单体双角色串流应用：一个软件同时是 Moonlight 式 Client 与 Sunshine 式 Host；Rust + GTK4 桌面，移动/鸿蒙/iOS 原生壳绑同一 Rust 核心。
- 目标平台：上述 9 端。

## 关键裁决（用户已拍板）
- D-01 自有协议优先；D-04 Apache-2.0；范围=可玩闭环原型（跳过 M0 CI 门禁）。
- 端口：唯一入口 `48010`（HXP1 握手 + HXS1 流按 magic+stream 字节分流）。mDNS `_hermitix-host._tcp.local`，ALPN 预留 `hxp/1`。
- 抖动缓冲默认 8ms（硬上限 50ms）。

## 工程约定
- workspace 10 crate，`hermitix-*` 前缀；错误三层：`HermitixError`(u16)/`HermitixDomainError`/`HermitixProblem`。
- **命名统一**：crate=bin=项目名 hermitix-twin；禁止再出现 hermitix-app。
- **单实例双防护**：互斥体+FindWindowW 置前 + activate 守卫；设置页可关（测试多开）。WiX 必须带 `-ext WixToolset.UI.wixext`。
- 工具链：系统 stable（勿建 rust-toolchain.toml）；tuna 镜像可用。**git 仓库已建（2026-11-28 基线 8bd253c，131 文件）**：每轮迭代须提交；本地身份 spinach（邮箱占位，待用户替换真实邮箱）。
- GTK4 0.11/libadwaita 桌面 UI；glib 0.22 无 MainContext::channel（async-channel + spawn_future_local）；事件控制器回调返回 `glib::Propagation`。
- 长编译用后台任务；.cargo-build-lock 残留会卡编译需清理。路径含零宽 U+200C：Read/Grep/Glob 绝对路径，Edit/Write 相对路径；委派 Agent 写文件须强调绝对路径。

## 研发进度（里程碑）
- M1.1 完成：握手/AEAD/TOFU/输入回传。
- M2-T01 完成：单端口分流 stream_kind + shared/detached/feed_packet API。
- M2-T02~T08 完成（2026-11-27）：MF H.264+JPEG 回退；GPU 三级捕获管线（Tier1→2→3 降级）；音频+四流；IT-01~10；StreamStats；bench；72 测试绿。
- **PC 端完成（2026-11-27）**：E2E 闭环 51 帧 1:1/3.9ms + injector 5/5；MSI（可选安装位置/per-user）+ 便携目录，证据见构建发布.md §10。
- **交互 v0.2.0 落地（2026-11-28）**：HXP1 加 VERIFY 校验往返+client_name（错误 PIN 握手期即拒，74 测试绿）；UI 重写（ui.rs：角色首屏/主机/客户端/观看+☰菜单+设置弹窗，删演示模式，Phase/Failed 类型化）；单实例=设置页开关（HT_ALLOW_MULTI=1 旁路）；发现=mdns-sd 进程内；防火墙降级为文案提示（M4 再评）。MSI SHA 前段 312ab62e；UI 待按《UI验收清单.md》真人走查。GTK 坑：box 保留字、先 clone 控件再挂 move 闭包、set_icon_name(&str)、add_action(&a)。
- **鸿蒙 NAPI 完成（#51/#52）**：platforms/harmony/napi/ 四件套 + 探针实证（空 PIN 真连走通 VERIFY 往返）；真机构建待 DevEco（M3-T05）。待办：UI 真人走查（UI验收清单.md）；性能债仅剩 Tier1 D3D-aware 硬件验证。原型 outputs/hermitix-twin-hifi/，专家墨白 ex_o2MJq41uYb7d 未启用。坑：bindings cdylib 会被其他包构建清出 target，用前重建。
- **v0.2.4（2026-11-28）**：2s 加密 Keepalive + 主机 8s 认证包超时 + 会话线程统一回收 + 连续客户端重 accept；accept 尊重 socket 读超时，HostWaiting UI 与音频热切换句柄修复。全 workspace 77/77、回环 14/14、twin check 通过。观看中自动重连与 B7/B8/C8/D5 真人验收待做。WXS 生成须原子替换。
- **v0.2.5 黑屏热修（2026-11-28）**：默认 CPU 主动抓屏，`HT_GPU=1` 实验 GPU 且 2s 无产出回退；H.264 失败/2s 空输出切 JPEG；主机等待页真实快照；客户端 10s 首帧/12s 中断看门狗；NV12 标准 U,V。媒体 13/13、MF 1/1、看门狗 1/1、回环 14/14、真实 E2E 45/45+输入 8/8。绿色 ZIP `dist/hermitix-twin-v0.2.5-win64-portable.zip`（39 文件，SHA `e11f7c3336971c1e976c3b484e361a72b8fa032adc6b678c8a7483866ae78e3c`）校验通过；双机 GTK 页面、多显卡/多显示器与自动重连待办，未生成 MSI。