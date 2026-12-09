# UI验收清单-制品记录-后期（分2/2 · 追加批次记录（单实例配置项失效修复，）

> 按规则 22（单文档 ≤15,000 UTF-8 字节）拆出。母文件为索引。

## 追加批次记录（单实例配置项失效修复，2026-12-04，非发布制品）

- 背景：用户报障「单实例的配置项失效了」——设置页「同时只运行一个实例（关闭后下次启动可多开）」关掉后，release 构建下第二次启动依然无法多开（第二实例静默 exit 0、窗口都不出现）。
- 根因：单实例是两层独立防护——Win32 命名互斥体（single_instance）+ GApplication 唯一语义（同 application_id 第二实例经 D-Bus 转交首实例后退出）。旧实现让设置页开关只旁路互斥层，NON_UNIQUE 标志只认 HT_ALLOW_MULTI（release 构建编译期剔除，v0.9.1 安全收口）——关开关只拆第一层，第二层照旧吞实例。
- 修复：纯函数 multi_instance_wanted 作两层防护唯一裁决出口（来源 = 设置页开关[持久化] 或 HT_ALLOW_MULTI=1[仅 debug]），互斥层条件与 NON_UNIQUE 标志共用。main.rs 新增 tests 模块 3 单测。
- 实证（用户实例运行中，隔离目录 + 完整合法 config，重建 release 构件双向验证）：single_instance=false → 第二实例真实并行运行（建窗/mDNS 广播/存活；修复前静默退出）；true（默认）→ 互斥层退出并留日志，默认防护零回归。
- 门禁：全 workspace **360 passed / 0 failed / 2 ignored**（357 + 3）；clippy 零告警。
- 待真人验收：⑫ **单实例开关**——设置页关闭「同时只运行一个实例」→ 重启 → 双击第二个副本：应弹出独立窗口、两窗并存各自可用（此前只有 debug + HT_ALLOW_MULTI 才能多开）；重新打开开关 → 重启 → 第二次启动应聚焦首窗而非新建（恢复单实例，含互斥层日志）。
## 追加批次记录（凭证登录踢出 RDP 占用，2026-12-04，非发布制品）

- 背景：用户复测 v0.9.2（口令通过后交还控制台）后反馈「登录还是不行」——要的是「把 RDP 登录踢出登录状态 + 当前登录成功」。补充事实：占用方 mstsc（踢断不自动重连）、点发送后没有明确回执。
- 根因补充：tscon 只把占用方挤到**断开态**（仍登录、可重连）≠「踢出登录状态」；且 tscon 外部命令无超时——异常环境（会话切换中/挂起）若永不返回，主机校验线程挂着不放，回执永不到达（客户端只等到 30s 超时）= 用户观感「没有回执」。
- 修复：TakeoverPlan{reattach, kick} 纯函数裁决（+4 单测）——口令通过后先 tscon 接回同账号本地断开会话，再对「占控制台的远程会话」WTSLogoffSession 注销（踢出登录状态；绝不注销自己/接管目标）；pick_reattach_target 强化：远程断开会话一律不作接管目标；tscon 改 run_command_with_timeout（10s 超时即 kill）保回执必达；引导卡 RDP/锁屏两态文案同步。
- 门禁：全 workspace **364 passed / 0 failed / 2 ignored**；clippy 零告警。
- 待真人验收（本批决定性）：⑬ **踢出 RDP 占用 + 登录成功**——主机被 mstsc 占用 → 观看端连接 → 引导卡输主机账号口令 → 期望回执「口令已通过主机校验；已执行 tscon N /dest:console（会话交还控制台）；已注销占用控制台的远程会话 M（踢出登录状态）」→ mstsc 端被注销（需重新登录才能再连）、主机物理屏出现本机桌面、观看端画面自动续推；权限不足时至少断开占用方且回执如实说明；app 跑在被接管的远程会话内时回执如实告知（不硬踢自己）。
## 追加批次记录（凭证登录回执可见性收尾，2026-12-04，非发布制品）

- 背景：用户反馈「没有看到明确的回执显示」。主机侧 v0.9.4 已修超时护栏（回执必达）；本批收客户端侧的落位与可见性。
- 根因：UiMessage::LoginReport 的落位带 page == PAGE_WATCH 条件——引导卡弹出后页面若已因断线回落，回执只写日志、界面什么都不显示。
- 修复：有 guide_state 即重弹卡片摆结果；结果同步观看页统计行（「知道了」收卡后仍有显眼落点）；on_login_report（重试计数/锁定/授权记录）不再依赖页判；30s 未回执提示补主机侧日志排查指引（「设置 → 显示日志区域」看「收到凭证登录请求」）。
- 门禁：全 workspace **364 passed / 0 failed / 2 ignored**；clippy 零告警。
- 待真人验收：⑭ **回执可见性**——复测 ⑬ 全流程时，点「发送凭证登录」后状态行应立即出现「凭证已加密发出，正在主机本地校验…」，数秒内出现明确回执（ Accepted/账号或口令错误/主机无法执行 三种之一）；杀主机进程造不回执时，30 秒后应出现带排查指引的超时提示；断线回落后回执到达仍应可见（重弹卡片或统计行）。
## 追加批次记录（开机自启回执链路修复 + 凭证登录诚实回执收尾，2026-12-05，非发布制品）

- 背景：v0.9.x 凭证登录/无人值守恢复链的缺陷复核延续。发现开机自启提权链**两个叠加的静默失效缺陷**（v0.9.0 引入）：设置页开/关「无人值守·开机自启」UAC 授权后界面无任何结果（成功失败都不可见），开关勾选态也不翻转。
- 根因：① 结果回传文件路径由父子进程**各自用本进程 pid 推导**——提权子进程是另一进程（pid 不同），子写 `autostart-result-<子pid>.txt`、父永远轮询 `autostart-result-<父pid>.txt`，结论永不到达（系统侧其实已改完，父只会走到 144s 误报超时）；② 结果轮询挂在**对话框临时 Label** 上（tick 检查 root()），对话框发起提权后即销毁/孤儿 Label → 第一个 tick 轮询链即断，连同超时收尾都不触发。
- 修复：结果路径改由**父进程生成**并经命令行显式传给子进程（build_apply_param/parse_apply_args/run_apply_command 五参协议，三处同步点有往返单测锁定）；轮询链去掉控件生命周期依赖（Rc<PathBuf> 逐 tick 传递）；发起前预清陈旧结果文件；设置页新增 `boot_start_status` 状态行（初值按 schtasks/Winlogon 真实态，提权结果实时落这行）；顺带修 clear_autologon 注册表路径 typo。另收口上一轮「诚实回执」改动（TakeoverOutcome：应用自身会话随接管恢复桌面才承诺画面续推，服务会话/被接管远程会话形态如实说明）。
- 门禁：全 workspace 测试通过（twin **140 passed / 0 failed / 2 ignored**，含 6 个新单测：父子路径一致性往返、disable 空口令放行但结果路径必填、GUI 启动不受影响、接管存亡裁决×3）；clippy 零告警。
- 待真人验收：⑮ **开机自启回执可见性**——设置页开启：UAC 授权后状态行应出现「已开启：开机计划任务与自动登录均已生效」且开关翻转为开；关闭：状态行出现关闭结果且开关翻转为关；UAC 取消时如实提示未开启；沿承⑩重启验证（自动登录+应用拉起）与凭证登录批次⑬⑭。



## 本轮制品记录（v0.9.0，2026-12-05）

- 文件：`dist/hermitix-twin-v0.9.0-win64-portable.zip`（v0.9.0 无人值守恢复链 + 静态主机版）
- 内容：主程序 + GTK4/VC 运行时闭包 DLL + schema/pixbuf，ZIP 根目录 `hermitix-twin-0.9.0-win64/`。
- ZIP 大小：18,915,917 字节。
- SHA-256：`9bd0da501a2981bb28f671a6db91e299e1e80f3121e478a488ee346bac6bd9e3`。
- MSI：`dist/hermitix-twin-v0.9.0-x64.msi`（14,881,432 字节；scripts/build_msi.sh 构建；per-user、可选安装位置；未签名，RK-05 待证书；ProductCode {3DA6A9AC-986A-4A77-A366-33038AEDCF5E} 存证 packaging/windows/product_code.txt，UpgradeCode {1E556DBD-0F62-6654-6DAD-718C60483AB8} 未变；SHA-256 `7147eed2a34407eb0ed160468eb397827f63c0b5480de53d3665f304605e20df`）。
- 状态：tag v0.9.0 与 main 已推 gitee；manifest latest=0.9.0；**Gitee Release 已上线（id 1407092，zip + MSI 双附件，匿名复核 sha 均与本地一致）**；按「只留最新版」策略 v0.8.0 Release（id 1404090）已删除（tag 保留）。
- 本版特有验证：全 workspace **347/347**（2 ignored：live 网络项）；clippy 零告警；zip/MSI 双附件匿名复核 sha 均一致。
- 未覆盖（自动测试不可替代）：双机真人走查 ⑦（静态主机）/⑧（R1 保持登录）/⑨（一键重启）/⑩（开机自启，需真实重启）四批 + 沿承项；MSI 安装/卸载链真机；MSI 代码签名（RK-05 待证书）。

## 本轮制品记录（v0.9.1，2026-12-05）

- 文件：`dist/hermitix-twin-v0.9.1-win64-portable.zip`（v0.9.1 安全收口版：调试开关编译期剔除，功能面与 v0.9.0 一致）
- 内容：主程序 + GTK4/VC 运行时闭包 DLL + schema/pixbuf，ZIP 根目录 `hermitix-twin-0.9.1-win64/`。
- ZIP 大小：18,915,522 字节。
- SHA-256：`0e8e8d3403b8b4631c3e5c36d001eb41e662865897c31d0e9fcef57174cfad06`。
- MSI：`dist/hermitix-twin-v0.9.1-x64.msi`（14,885,528 字节；scripts/build_msi.sh 构建；per-user、可选安装位置；未签名，RK-05 待证书；ProductCode {9ECA2AF0-AA8B-418D-A2DB-205E2C0FF227} 存证 packaging/windows/product_code.txt，UpgradeCode {1E556DBD-0F62-6654-6DAD-718C60483AB8} 未变；SHA-256 `62b7b8c5f070dac277972c4cb430f846d095457f2b27849c37a4146169bf99f2`）。
- 状态：tag v0.9.1 与 main 已推 gitee；manifest latest=0.9.1；**Gitee Release 已上线（id 1407252，zip + MSI 双附件，匿名复核 sha 均与本地一致）**；按「只留最新版」策略 v0.9.0 Release（id 1407092）已删除（tag 保留）。发版链经 publish.sh 跑至 MSI 附件上传步遇 curl 35 网络瞬断中断，剩余步骤（MSI 上传→双附件匿名复核→发布记录补全→删旧 Release→同步草稿）已逐一手动完成并复核。
- 本版特有验证：debug 门禁全 workspace **347/347**（2 ignored：live 网络项）；release-profile twin 单测 **116/0**（被剔除用例正确排除）；clippy 零告警；binary grep 验证 release exe 中 HT_DUMP_PIN/HT_PIN_STATIC/HT_SHOW_LOOPBACK/HT_ALLOW_MULTI/HT_TEST_PORT 字符串完全消失（HERMITIX_DATA_DIR 保留，属 paths 落盘总闸非调试代码）。
- 未覆盖（自动测试不可替代）：沿承 v0.9.0 全部真人走查项（⑦⑧⑨⑩ 四批 + v0.7.1 七条 + v0.7.0 HDR 五条 + v0.8.0 按键映射五用例）；MSI 安装/卸载链真机；MSI 代码签名（RK-05 待证书）。同机双实例 e2e 必须使用 debug 二进制（脚本已同步）。

## 本轮制品记录（v0.9.2，2026-12-05）

- 文件：`dist/hermitix-twin-v0.9.2-win64-portable.zip`（v0.9.2 凭证登录 RDP 占用修复版：口令通过后一律尝试交还控制台 + 主机侧环境性采集失败 120s 宽限 + 引导卡文案同步；协议/配置结构零变更）
- 内容：主程序 + GTK4/VC 运行时闭包 DLL + schema/pixbuf，ZIP 根目录 `hermitix-twin-0.9.2-win64/`。
- ZIP 大小：18,911,547 字节。
- SHA-256：`2be63faab1c76dd754e85cdf7aa31cce9cef7782dad8324fbd0ecdb95bda1224`。
- MSI：`dist/hermitix-twin-v0.9.2-x64.msi`（14,860,952 字节；scripts/build_msi.sh 构建；per-user、可选安装位置；未签名，RK-05 待证书；ProductCode {569AE984-1502-4BA1-91FF-F874C97060E2} 存证 packaging/windows/product_code.txt，UpgradeCode {1E556DBD-0F62-6654-6DAD-718C60483AB8} 未变；SHA-256 `c77c1fbff064f670335440bf8c9120e2635e7b0fcf8e8d32ae790fc302577eb0`）。
- 状态：tag v0.9.2 与 main 已推 gitee；manifest latest=0.9.2；**Gitee Release 已上线（id 1407725，zip + MSI 双附件，匿名复核 sha 均与本地一致）**；按「只留最新版」策略 v0.9.1 Release（id 1407252）已删除（tag 保留）。
- 本版特有验证：debug 门禁全 workspace **356/356**（2 ignored：live 网络项；v0.9.2 批次新增 +10：reattach 裁决/账号归一 8 + 采集宽限 1 + WTS 真实 FFI 对拍 1）；release-profile twin 单测 **126/0**；clippy 零告警。
- 待真人验收（本版新增）：⑪ **凭证登录 RDP 占用**——主机被 RDP/远控软件占用（或本机会话被挤到断开态、物理屏停在登录界面）→ 观看端连接后引导卡输入主机账号口令发送 → 主机回执「口令已通过主机校验；已执行 tscon …（会话交还控制台）」→ 主机物理屏桌面恢复、观看端画面自动续推；口令错误按 M4-D 三次失败锁定逻辑提示；主机真锁屏（无断开会话可接回）时回执如实引导本机解锁、不谎称成功；主机停在登录界面且无任何已登录会话时如实告知（不假称已在控制台）。
- 未覆盖（自动测试不可替代）：沿承全部真人走查项（⑪ 本版 + ⑦⑧⑨⑩ v0.9.0 四批 + v0.7.1 七条 + v0.7.0 HDR 五条 + v0.8.0 按键映射五用例）；MSI 安装/卸载链真机；MSI 代码签名（RK-05 待证书）。
- 备注：发布链 publish.sh 首跑在「清理 dist 旧制品」步因本机 v0.9.1 应用实例仍在运行（EBUSY）中断，MSI 段经 PUBLISH_FROM=msi 续跑一次通过；v0.9.1 bundle 目录待该实例退出后清理。

