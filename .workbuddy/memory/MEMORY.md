# Hermitix Twin 项目记忆（长期）

## 项目定位
- 单体双角色串流应用：一个软件同时是 Moonlight 式 Client 与 Sunshine 式 Host；Rust + GTK4 桌面，移动/鸿蒙/iOS 原生壳绑同一 Rust 核心。
- 目标平台：上述 9 端。

## 关键裁决（用户已拍板）
- D-01 自有协议优先；D-04 Apache-2.0；范围=可玩闭环原型（跳过 M0 CI 门禁）。
- 端口：唯一入口 `48010`（HXP1 握手 + HXS1 流按 magic+stream 字节分流）。mDNS `_hermitix-host._tcp.local`，ALPN 预留 `hxp/1`。
- 视频抖动缓冲默认 8ms（硬上限 50ms）；音频起播缓冲默认 30ms，可配 10～100ms。

## 工程约定
- workspace 10 crate，`hermitix-*` 前缀；错误三层：`HermitixError`(u16)/`HermitixDomainError`/`HermitixProblem`。
- **命名统一**：crate=bin=项目名 hermitix-twin；禁止再出现 hermitix-app。
- **单实例双防护**：互斥体+FindWindowW 置前 + activate 守卫；设置页可关（测试多开）。WiX 必须带 `-ext WixToolset.UI.wixext`。
- 工具链：系统 stable（勿建 rust-toolchain.toml）；tuna 镜像可用。**git 仓库已建（2026-11-28 基线 8bd253c，131 文件）**：每轮迭代须提交；本地身份已定为 **aspinacher <aspinacher@qq.com>**（中文名 一颗菠菜，一一对应提交 85002af 起；此前历史提交署名仍为占位 spinach，是否重写历史待用户定夺）。
- GTK4 0.11/libadwaita 桌面 UI；glib 0.22 无 MainContext::channel（async-channel + spawn_future_local）；事件控制器回调返回 `glib::Propagation`。
- 长编译用后台任务；.cargo-build-lock 残留会卡编译需清理。路径含零宽 U+200C：Read/Grep/Glob 绝对路径，Edit/Write 相对路径；委派 Agent 写文件须强调绝对路径。

## 研发进度（里程碑）
- M1.1 完成：握手/AEAD/TOFU/输入回传。
- M2-T01 完成：单端口分流 stream_kind + shared/detached/feed_packet API。
- M2-T02~T08 完成（2026-11-27）：MF H.264+JPEG 回退；GPU 三级捕获管线（Tier1→2→3 降级）；音频+四流；IT-01~10；StreamStats；bench；72 测试绿。
- **PC 端完成（2026-11-27）**：E2E 闭环 51 帧 1:1/3.9ms + injector 5/5；MSI（可选安装位置/per-user）+ 便携目录，证据见构建发布.md §10。
- **交互 v0.2.0 落地（2026-11-28）**：HXP1 加 VERIFY 校验往返+client_name（错误 PIN 握手期即拒，74 测试绿）；UI 重写（ui.rs：角色首屏/主机/客户端/观看+☰菜单+设置弹窗，删演示模式，Phase/Failed 类型化）；单实例=设置页开关（HT_ALLOW_MULTI=1 旁路）；发现=mdns-sd 进程内；防火墙降级为文案提示（M4 再评）。MSI SHA 前段 312ab62e；UI 待按《UI验收清单.md》真人走查。GTK 坑：box 保留字、先 clone 控件再挂 move 闭包、set_icon_name(&str)、add_action(&a)。
- **鸿蒙 NAPI 完成（#51/#52）**：platforms/harmony/napi/ 四件套 + 探针实证（空 PIN 真连走通 VERIFY 往返）；真机构建待 DevEco（M3-T05）。待办：UI 真人走查（UI验收清单.md）；性能债仅剩 Tier1 D3D-aware 硬件验证。原型 outputs/hermitix-twin-hifi/，专家墨白 ex_o2MJq41uYb7d 未启用。坑：bindings cdylib 会被其他包构建清出 target，用前重建。
- **v0.2.4～v0.2.6（2026-11-28）**：完成会话 Keepalive/超时回收与连续 accept；CPU 主动采集、H.264/JPEG 降级、首帧/中断看门狗和 NV12 修复；51 处同步线程异步 `send()` 改 `send_blocking()`，恢复 Pin/Phase/Frame 等 UI 投递。v0.2.6 全 workspace 80/80。
- **v0.2.7（2026-11-28）**：UDP 4 MiB+pacing+8 帧有界重组；mDNS 30s 过期/显式移除；设置页完成 GPU 选择、分辨率/fps/画质/码率、77 键映射、视频与音频起播缓冲热更新、单标题栏/关闭最小化。H.264 动态 Level，非 16 对齐按 coded size 解码并裁剪，SPS 变化恢复。102/102 通过。当前绿色包 `dist/hermitix-twin-v0.2.7-win64-portable.zip`（39 文件，SHA `7c0745d60ca0e2ff7b6c01d71ea29b67c65de775678685bed5be42cdea3c7b58`），未生成 MSI。物理双机/GTK/实体 GPU/远端按键仍待真人验收；观看中自动重连、多显示器未完成。
- **v0.2.8（2026-11-29，已上线）**：分支 master→main（远端默认分支已切换、旧 master 删除）；作者信息统一 aspinacher/一颗菠菜；Windows 单窗口修复（windows_subsystem + logsink 内存日志面板）；**观看中自动重连**（1s→8s 退避，确定性错误/手动断开不重连，测试覆盖）；**多显示器捕获选择**（capture_monitor 配置 + 设置页下拉 + DXGI 输出索引，GPU 失败仍按所选显示器回退 CPU）；storage 治理报告 + stage-1/2 清理（target 20G→11G）。制品 zip+MSI 已上 Gitee Release（id 1381981），manifest latest=0.2.8（线上实证，updater live 测试绿）；130/130 测试绿；制品启动冒烟通过（主窗口标题正常）。MSI 未签名（RK-05 待证书）。剩余人工项：双机 GTK 走查（D6/A5/D14-16）、Tier1 D3D-aware 实体 GPU、远端按键、git 历史重写（用户暂不重写 spinach 旧署名）。发布脚本已修 4 处（函数前移/add -f/SIGPIPE/断点续跑）。- **v0.2.9（2026-11-29，已推 gitee main 701dfef，仅代码未发版）**：日志面板支持手工调整大小——底部状态栏+日志面板改为 GtkPaned 垂直分隔面板（wide_handle，resize_start/resize_end 相反配置），拖分隔条实时调整高度（clamp 180–640），折叠态拖开即展开，高度持久化 config.log_panel_height（800ms 去抖写盘+退出同步补写）。关键坑：Paned 末端 Box 必须给 log_panel set_vexpand(true) 才会分配划出的高度（否则留白带）；position-notify 自触发要 log_sash_guard 屏蔽；初始位置靠 timeout 重试 snap 到 max_position（折叠静息位）。workspace 132/132。待真人按 UI验收清单 D17 走查（需 cargo run 自建，未生成新制品）。**更新入口可发现性修复（3eea6e5）**：用户反馈找不到更新按钮/配置项——「自动更新」分区从设置弹窗底部移至顶部；☰ 菜单新增「检查更新…」（打开设置+立即触发检查），新增 D18 验收。
- **v0.3.5（2026-11-29，已推 gitee main，tag v0.3.5+制品已生成，Release 附件待 GITEE_TOKEN）**：观看沉浸模式（ImmersiveMode 三态：全屏 fullscreen()/无边框 undecorate+maximize；F11=win.immersive-toggle accel 常规↔全屏往返、ESC 仅全屏态本地消费、☰ 四项定向动作、Overlay 浮动退出条 4s 淡出+motion 重显、离页/错误 Phase 自动回 Windowed、sync_immersive_from_window 轮询回写系统手势、键鼠回传侧跳过 F11/沉浸态 ESC；config.immersive_on_connect 持久化+未知值回落）；更新 404 报障修复（describe_http_failure 中文映射+probe_asset 下载前预检+打开发布页按钮+状态行可复制；根因实证：manifest raw 200 但 v0.3.3/v0.3.4/v0.3.5 的 Gitee Release 从未创建=附件直链必 404）；☰ 菜单按钮 CSS 三态+焦点环（GTK4.24 无 outline、弃 @accent_color，用 alpha(currentColor)）。zip 16,031,815B/sha 9c6f97f9、MSI 12,472,320B/sha d32828de；164/164 中含 M4-A 新增。坑：set_immersive 等改 `self:&AppRef`（E0521），sync_immersive_from_window 别忘一起改（E0599）；版本 bump 先提交 Cargo.lock 再跑 release.sh（要求工作区干净）。
- **M4-A 协议层（2026-11-29，ef34c0f，M4-B 待续）**：session crate ACK 尾部 1 可选字节 HostSessionState（0x00/0x01 RDP/0x02 安全桌面/0x03 未知；旧 41 字节 ACK=Available 保旧行为，约定外字节=Unknown 保守引导）；HandshakeResponder::with_state_probe(fn 指针)、handshake_with_state() 新 API+handshake() 旧签名保留。待续：runtime 主机装 winsession::host_session_state 探针、connect_once 收 state 发 UiMessage、UI 引导卡片（M4-B，见 远程连接与桌面会话设计.md §12）。
- **清理方案 v2.0（2026-11-29，ef34c0f，只盘点未执行）**：docs/研发实施/旧制品与过时文件清理方案.md。现状：target 24G（debug build 18G/325 hash 副本+incremental 2.3G，release 3.6G 发布链在用）、dist 481M、git 17M；可自动清=incremental/wixpdb/旧 log/4 空目录/gc；需人工确认=debug build 全清（sweep 保 30 天 vs 全清+bindings cdylib 重建）、旧版 zip/MSI（v0.3.0~0.3.5 从未上传 Release=本地唯一副本，先归档 dist/archive/）、git rm --cached v0.2.7 zip+强推（阶段 3 单独拍板）。执行纪律：bundle 备份/禁 rm -rf/小批量/批后验证。D 盘 96G 可用（87%）。
- **v0.4.0 UI 四页重构（2026-11-30，0ebdcd6，已推 gitee main，未发版）**：页面=远程协助/设备/设置/观看（Stack，主机功能收敛进远程协助页「远程协助本机」区；投屏副屏主机页与 ☰ 主菜单删除）；☰ 功能并入设置页「应用与关于」（诊断/关于/沉浸三态/退出）+「常规」（显示日志区域）；设置改页头常驻保存+「已保存」反馈；远程协助他人=设备下拉（在线+互信+手动，签名防抖 ra_combo_sig 防刷新抽换）；「刷新配对码」+30s 自动轮换（runtime host_pin 热写入，每次 accept 前重建 responder，在途会话不受影响）；设备页主区=互信设备（TrustStore::entries+授权记录合并点击直连）。坑/修复：entries 同毫秒 tiebreak 指纹（偶发单测失败根因）；互信列表 desc+名称 tiebreak；设置页错误跨访问残留（set_error_label 弱引用进页清空）；保存闭包 move 冲突；RA 页整页 ScrolledWindow（启动瞬态 GTK measure 警告，GUI 子系统用户不可见）。workspace 26 组测试全绿；冒烟通过。待：GTK 真人走查 D43–D50；sunshine 占 48010 两条集成测试仍 skip。
- **v0.4.0 打磨（2026-11-30，753fcd5，已推 gitee main，未发版）**：三类发现刷新防抖+设备名空兜底+设备页滚动。①互信列表 trust_cache（TrustStore mtime+长度缓存，文件未变不重读磁盘）+ trusted_sig 内容签名（含在线态）未变跳过整表重建；②设备页在线主机 dev_list_sig=id/name/addr 拼接（device_list_signature，**不含每轮变的 last_seen**）未变跳过重建；③start_host 设备名空值兜底 hermitix-<pid>（手改 config.json 空名不再广播空名，ra_host_ident 同源）；④build_devices_page 返回 gtk4::Widget+整页 ScrolledWindow（与 build_ra_page 同构）。新增单测 device_list_signature_ignores_order_and_last_seen。全 target 零警告；workspace 189 全绿；HT_ALLOW_MULTI=1 冒烟过。坑：file_stat 是 Option<(mtime,len)，缓存写盘时勿直接 .0/.1——先 if let Some((mtime,len))=&file_stat。远端名 gitee（无 origin）。
