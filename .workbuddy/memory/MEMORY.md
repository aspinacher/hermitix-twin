# Hermitix Twin 项目记忆（长期）

## 项目定位
单体双角色串流应用（Moonlight 式 Client 与 Sunshine 式 Host 合一）；Rust + GTK4 0.11/libadwaita 桌面壳，移动/鸿蒙/iOS 原生壳绑同一 Rust 核心。D-01 自有协议优先；D-04 Apache-2.0。唯一端口 48010（HXP1 握手 + HXS1 流按 magic/stream 字节分流）；mDNS `_hermitix-host._tcp.local`；视频抖动缓冲 8ms（硬上限 50ms）、音频起播 30ms（10~100ms 可配）。

## 工程约定
- workspace 14 crate，hermitix-* 前缀；错误三层 HermitixError/HermitixDomainError/HermitixProblem；bin=项目名 hermitix-twin。
- 单实例双防护（互斥体+FindWindowW 置前+activate 守卫；设置页开关可关，HT_ALLOW_MULTI=1 旁路）；WiX 必带 -ext WixToolset.UI.wixext；MSI 每次 wix build 重生成 ProductCode，复建须同步 releases/README/UI验收清单/product_code.txt 四处。
- 工具链系统 stable（勿建 rust-toolchain.toml）。git 身份 aspinacher <aspinacher@qq.com>；远端 gitee。2026-11-30 历史手术已强推，旧 SHA 全废（映射见 docs/研发实施/git历史重写记录-2026-11-30.md）。
- GTK 坑：CSS 不支持 /* */ 与 line-height；GTK4.24 无 outline（用 alpha(currentColor)）；glib 0.22 无 MainContext::channel；事件控制器回调返回 Propagation；Paned 末端 Box 需 vexpand(true)；路径零宽 U+200C 已消除（2026-12-02 工作区改名纯名 hermitix-twin）。
- 单测落盘纪律：测试严禁写真实数据路径；落盘用例用 HERMITIX_DATA_DIR 隔离子目录并 remove_var 收尾，其余内存构造；updater 用例落 target/updater-test。
- 发布链：scripts/release.sh（测试门禁 cargo test --workspace --all-targets --test-threads=1 →bundle→zip+sha→manifest→commit/tag/push→Gitee Release 上传→匿名复核；GITEE_TOKEN 存 ~/.gitee_token 不进 git，无 token 以 42 停）；scripts/build_msi.sh 固化 MSI；dist 被 gitignore，git add 需 -f。
- 自主推进纪律：目标/范围明确直接做；仅三种情况暂停（不可逆操作[发版链除外]/可能破坏现有代码或数据/关键歧义）。每轮迭代提交推送 gitee。
- 发版零确认（2026-12-02 用户指令）：达到可发布状态直接发版；删旧 Release（只保留最新版策略）不再单独请示。
- 最小任务交接文档纪律：每个可独立验证任务完成即出交接文档（七要素），落 docs/研发实施/交接-<主题>.md；未达可交付状态不提前生成。

## 里程碑（v0.2.x~v0.4.1 细节见 README/dist/releases/交接文档）
- v0.4.2 GOP 优化+设备删除+视觉重设计；v0.4.3 互信 Phase 1（DeviceIdentity/TrustLevel 三级/免 PIN 快速通道 TRUST_OK，修登录四缺口 G-1~G-4）；v0.4.4 UI 布局重设计（section_card/page_header）；v0.4.5 文案 22 条+纯自动发现选主（删手动输入；跨网段主机补法=设置页高级静态主机，未做）；v0.4.6 冒烟告警微修（变更守卫）；v0.4.7 可读性+引导卡窄窗口+主机可用性（ICMP 10054/10053 瞬态容忍+回环绑 0.0.0.0:0）；v0.4.8 显式色板 8 套 WCAG AA+主题切换（core ThemeChoice）；v0.5.0 CSD 标题栏+底部状态栏+自动更新全功能（分钟级周期/重试退避 30→90→240→600s/UPDATE_BAT 保留用户数据+CRLF 修复）；v0.5.1 UI 七项实机反馈修复（默认开主机/配对码 60s/日志收起留白/配色斑秃收编/标题移除/四字导航/CSD 收口）；v0.5.2 本机发现过滤（广播 ID+本机地址集，修旧 pid 残留复现）+标题栏回归 HeaderBar title_widget 默认机制（删空容器占位 hack）+tscon 输出按 CP_ACP 解码（修 U+FFFD 乱码，Cargo 新增 Win32_Globalization）；v0.5.3 断开重连看不到设备报障修复（requery 保活：stop_browse 连带清服务类型缓存再 browse，UI 客户端页 15s 节拍；根因=mdns-sd 监听流只推「记录出现/变化」事件而本机 30s 摘除远短于 PTR 缓存寿命）+静止桌面新观看端黑屏修复（DXGI 无变化不出帧，CPU GDI 补发当前桌面帧+新观看端强制 IDR+2s 重同步；VideoEncoder::request_keyframe trait 接线）。
- v0.5.2 本机发现过滤（广播 ID+本机地址集，修旧 pid 残留复现）+标题栏回归 HeaderBar title_widget 默认机制（删空容器占位 hack）+tscon 输出按 CP_ACP 解码（修 U+FFFD 乱码，Cargo 新增 Win32_Globalization）；v0.5.3 断开重连看不到设备报障修复（requery 保活：stop_browse 清服务类型缓存再 browse，UI 15s 节拍；根因=mdns-sd 监听流只推「记录出现/变化」事件而 30s 摘除远短于 PTR 缓存寿命）+静止桌面新观看端黑屏修复（DXGI 无变化不出帧，CPU GDI 补发当前桌面帧+新观看端强制 IDR+2s 重同步；VideoEncoder::request_keyframe trait 接线）。
- **当前（2026-12-04 18:05）**：**v0.7.1 已上线**（Gitee Release id 1403889，唯一在线 Release；tag v0.7.1；manifest latest=0.7.1；v0.7.0 Release 1402935 已删 tag 保留）。五项报障修复版：① 登录健壮化三层（auth_pending 45s 宽限看门狗暂停[stall_watchdog_paused] / 主机口令校验短命线程 host-auth + Arc<Mutex> 回执发送器保 seq，修「登录到一半被存活判定误杀」/ UI 30s 回执倒计时与重试[needs_guidance 首帧宽限 120s]）；② 更新链修复（备份·替换·回滚三行统一 /MIR + /XD backup logs tmp /XF 用户数据——嵌套根因=备份行把上次 backup 整个吞进新备份[实测 48G]；不生效根因=/E 只加不删；重启 start /D 固定工作目录）；③ 输入/媒体线程优先级 Input=Highest/Media=AboveNormal（仅 Windows）；④ resolution_advisory 模糊指引；⑤ 登录页上下堆叠。治理：release.sh prune_dist_artifacts 自动清旧制品（glob 只清根一级，archive/releases 零误伤）+ C 盘零输出。门禁 275/0/2，clippy 零告警。制品：zip 18,821,643 B sha ddd44836…768154 / MSI 14,791,320 B sha 6652c270…29ac3951；ProductCode {0CBD3A13-F045-4FE4-AAA6-78BC921CCDB3}（旧 {9D922920-…} 降史）。提交链 4ffba90→b80c06b→f21618e→d665a8d→5e4c2aa 均已推 gitee。冒烟通过（隔离数据目录/单窗口/广播 48010/约 2min/零残留）。**发版经 scripts/publish.sh 第三次一键端到端实跑一次通过**。交接：docs/研发实施/交接-五项报障修复-v0.7.1.md、交接-C盘输出治理.md、交接-v0.7.1发版.md。**待真人闭环**：v0.7.1 七条（登录不中断/回执超时/更新嵌套与生效/鼠标跟手/模糊提示/堆叠布局/C 盘零输出）+ v0.7.0 HDR 五条沿承（见 UI验收清单）。**R1 HDR、显示模式 P2/P3、触摸 P2、多语言 P2/P3、按键映射 P2-P4 属 v0.7/v0.8**（任务 #10/#12 已注分期）。v0.6.0 历史段见下。
- v0.6.0（历史，2026-12-03）：Gitee Release id 1400256 已按策略移除（tag 保留）；R1 HDR 10bit 链路全链（P1 探测/ P2-B 主机 HEVC Main10 链五条件发送门 / P2-C 客户端 P010 回放 PQ→SDR）+ 协议 v2 + R5 屏幕常亮 + R4 编解码三档 + R6 P1 显示模式 + R3 P1 触摸 + R2 P1 多语言。制品记录见 dist/releases/v0.6.0.md；交接 docs/研发实施/交接-v0.7.0发版.md。

## 关键历史结论
- Gtk measure 告警：0×0 预测量级联（Paned for_size=0 测 start_child）为 GTK 通用前置行为，release 残留 1 条记录在案；min/natural 告警对已被变更守卫消除。
- 「客厅主机」预置数据 = trust.rs 旧单测写真实 trust.json（2026-11-30 已全清）；zip 分发链本身干净。
- helper bat 必须 CRLF：cmd.exe 对 LF-only 批处理 goto/label 跳飞（2026-12-01 e2e 实证）。
- **审计结论（2026-12-03，交接-全量代码审计.md）**：全量排查无造轮子残留；UI 线程禁同步等待（UAC/status()/sleep 均冻结窗口——spawn + timeout_add_local 延迟重查）；libadwaita 未引入属架构决策非缺陷，引入需独立立项；sha2 全 workspace 统一 0.11；clippy doc_lazy_continuation（列表后总结行须空行分隔）工具链新 lint 已清零。

## 待办
- **【用户指令 2026-12-02】全量代码审计**：当前任务全部完成后，对全部代码自查「自己造轮子」行为——优先排查：自绘/占位/手工 hack 替代框架既有标准机制（如用空容器占位抑制 HeaderBar 默认标题，应改用 title_widget+halign 等默认方式）；发现同类即改回标准 API/机制。
- 真人走查：D56–D58/D59–D64/D65/D72–D78 等（需用户实机或双机；清单见 docs/研发实施/UI验收清单.md）。
- 无边框边缘缩放实机确认；MSI 代码签名（RK-05 待证书）；M3 鸿蒙真机铺开。
- target 防回涨：磁盘 <30G 按 docs/研发实施/旧制品与过时文件清理方案.md 阶段 1 复清。