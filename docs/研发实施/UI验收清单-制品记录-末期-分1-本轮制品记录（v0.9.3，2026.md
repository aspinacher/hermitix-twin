# UI验收清单-制品记录-末期（分1/2 · 本轮制品记录（v0.9.3，2026）

> 按规则 22（单文档 ≤15,000 UTF-8 字节）拆出。母文件为索引。

# UI 验收清单 · 制品与批次记录（制品记录-末期）

> 自 `UI验收清单-制品记录存档.md` 拆出（规则 22）。

## 本轮制品记录（v0.9.3，2026-12-05）

- 文件：`dist/hermitix-twin-v0.9.3-win64-portable.zip`（v0.9.3 单实例配置项生效 + 发版链加固版）
- 内容：主程序 + GTK4/VC 运行时闭包 DLL + schema/pixbuf，ZIP 根目录 `hermitix-twin-0.9.3-win64/`。
- ZIP 大小：18,913,936 字节。
- SHA-256：`0fe290e75ce18c7cd7dad381aa23a3c4c3e88299073af73450e2c51b9f351104`。
- MSI：`dist/hermitix-twin-v0.9.3-x64.msi`（14,869,144 字节；scripts/build_msi.sh 构建；per-user、可选安装位置；未签名，RK-05 待证书；ProductCode {F6F2B305-8AB7-408E-86CE-F4BF177D260A} 存证 packaging/windows/product_code.txt，UpgradeCode {1E556DBD-0F62-6654-6DAD-718C60483AB8} 未变；SHA-256 `bb64a156f0949c40f5738a89f339a899705fa753702c4d9011fa4c5fba9b566d`）。
- 状态：tag v0.9.3 与 main 已推 gitee；manifest latest=0.9.3；**Gitee Release 已上线（id 1407920，zip + MSI 双附件，匿名复核 sha 均与本地一致）**；按「只留最新版」策略 v0.9.2 Release（id 1407725）已删除（tag 保留）。publish.sh 第六次一键实跑全程零中断（prune 容错改造生效：v0.9.1 bundle 被运行中实例占用，告警跳过后正常闭环）。
- 本版特有验证：debug 门禁全 workspace **360/360**（2 ignored）；release-profile twin **127/0**；clippy 零告警；单实例开关真实构件双向实证（见交接-单实例配置项失效修复.md §4）。
- 待真人验收（本版新增）：⑫ **单实例开关**——设置页关闭「同时只运行一个实例」→ 重启 → 双击第二个副本：应弹出独立窗口、两窗并存各自可用；重新打开开关 → 重启 → 第二次启动应聚焦首窗而非新建。
- 未覆盖（自动测试不可替代）：沿承全部真人走查项（⑪⑫ 本两版新增 + ⑦⑧⑨⑩ + v0.7.1 七条 + v0.7.0 HDR 五条 + v0.8.0 五用例）；MSI 安装/卸载链真机；MSI 代码签名（RK-05 待证书）。
- 备注：v0.9.1 bundle 目录仍被本机运行中的实例占用（PID 46756，用户在用），prune 已按容错策略跳过并告警，待实例退出后清理。

## 本轮制品记录（v0.9.4，2026-12-05）

- 文件：`dist/hermitix-twin-v0.9.4-win64-portable.zip`（v0.9.4 凭证登录踢出 RDP 占用版）
- 内容：主程序 + GTK4/VC 运行时闭包 DLL + schema/pixbuf，ZIP 根目录 `hermitix-twin-0.9.4-win64/`。
- ZIP 大小：18,924,358 字节。
- SHA-256：`32e03bddbf9103e4aa813b4d5b2f9eee56fcf89bee9d08a0c9aadcddb926831e`。
- MSI：`dist/hermitix-twin-v0.9.4-x64.msi`（14,889,624 字节；scripts/build_msi.sh 构建；per-user、可选安装位置；未签名，RK-05 待证书；ProductCode {56C4C457-5714-4748-97EE-DCD983C894B8} 存证 packaging/windows/product_code.txt，UpgradeCode {1E556DBD-0F62-6654-6DAD-718C60483AB8} 未变；SHA-256 `a4161595a5cb3cac536d91017bff7c2a0dc369ff253a38cd95ecbd5590523c33`）。
- 状态：tag v0.9.4 与 main 已推 gitee；manifest latest=0.9.4；**Gitee Release 已上线（id 1408304，zip + MSI 双附件，匿名复核 sha 均与本地一致）**；按「只留最新版」策略 v0.9.3 Release（id 1407920）已删除（tag 保留）。publish.sh 第七次一键实跑全程零中断（prune 容错生效：v0.9.2 bundle 被运行中实例占用，告警跳过）。
- 本版特有验证：debug 门禁全 workspace **364/364**（2 ignored；踢出批次 +4）；clippy 零告警；真实 WTS FFI 对拍（枚举含 remote 字段）通过。
- 待真人验收（本版新增，决定性）：⑬ **踢出 RDP 占用 + 登录成功**——主机被 mstsc 占用 → 观看端连接 → 引导卡输主机账号口令 → 期望回执「口令已通过主机校验；已执行 tscon N /dest:console（会话交还控制台）；已注销占用控制台的远程会话 M（踢出登录状态）」→ mstsc 端被注销（需重新登录才能再连）、主机物理屏出现本机桌面、观看端画面自动续推；权限不足时至少断开占用方且回执如实说明；app 跑在被接管的远程会话内时回执如实告知（不硬踢自己）。
- 未覆盖（自动测试不可替代）：沿承全部真人走查项（⑬⑫⑪ + ⑦~⑩ + v0.7.1 七条 + v0.7.0 HDR 五条 + v0.8.0 五用例）；MSI 安装/卸载链真机；MSI 代码签名（RK-05 待证书）。
- 备注：踢出远程会话会强制结束该会话的进程（无保存提示），语义即「接管」——由主机账号口令持有者发起；非管理员身份且占用方是别的账号时注销失败，退化为断开并如实回报。

## 本轮制品记录（v0.9.5，2026-12-05）

- 文件：`dist/hermitix-twin-v0.9.5-win64-portable.zip`（v0.9.5 凭证登录回执可见性收尾版）
- 内容：主程序 + GTK4/VC 运行时闭包 DLL + schema/pixbuf，ZIP 根目录 `hermitix-twin-0.9.5-win64/`。
- ZIP 大小：18,924,983 字节。
- SHA-256：`7040eca6c1211c6b16ef99dba45aaaebfe2e911f6d22634edfbdaecb69128558`。
- MSI：`dist/hermitix-twin-v0.9.5-x64.msi`（14,893,720 字节；scripts/build_msi.sh 构建；per-user、可选安装位置；未签名，RK-05 待证书；ProductCode {313E7ED6-CF79-4C48-AD14-E1813F7906EB} 存证 packaging/windows/product_code.txt，UpgradeCode {1E556DBD-0F62-6654-6DAD-718C60483AB8} 未变；SHA-256 `726273833ccee67c5f41a05eee9973f56d4c33774e0cb2e9059c9d5b4588d458`）。
- 状态：tag v0.9.5 与 main 已推 gitee；manifest latest=0.9.5；**Gitee Release 已上线（id 1408472，zip + MSI 双附件，匿名复核 sha 均与本地一致）**；按「只留最新版」策略 v0.9.4 Release（id 1408304）已删除（tag 保留）。publish.sh 第八次一键实跑零中断（prune 容错生效：v0.9.2 bundle 仍被运行中实例占用，告警跳过）。
- 本版特有验证：debug 门禁全 workspace **364/364**（2 ignored）；clippy 零告警。
- 待真人验收（本版新增）：⑭ **回执可见性**——点「发送凭证登录」后状态行应立即出现「凭证已加密发出，正在主机本地校验…」，数秒内出现明确回执（三种结论之一）；杀主机进程造不回执时 30 秒后出现带排查指引的超时提示；断线回落后回执到达仍应可见（重弹卡片或统计行）。
- 未覆盖（自动测试不可替代）：沿承全部真人走查项（⑭⑬⑫⑪ + ⑦~⑩ + v0.7.1 七条 + v0.7.0 HDR 五条 + v0.8.0 五用例）；MSI 安装/卸载链真机；MSI 代码签名（RK-05 待证书）。

## 本轮制品记录（v0.9.6，2026-12-05）

- 文件：`dist/hermitix-twin-v0.9.6-win64-portable.zip`（v0.9.6 开机自启回执链路修复 + 凭证登录诚实回执收尾版）
- 内容：主程序 + GTK4/VC 运行时闭包 DLL + schema/pixbuf，ZIP 根目录 `hermitix-twin-0.9.6-win64/`。
- ZIP 大小：18,885,952 字节。
- SHA-256：`c4a439cfd1e027576af6b98664b5c6bd722fa2dcb235e618e0591aa0e3658ca7`。
- MSI：`dist/hermitix-twin-v0.9.6-x64.msi`（15,037,148 字节；scripts/build_msi.sh 构建；per-user、可选安装位置；未签名，RK-05 待证书；ProductCode {7DE70E7C-C06D-435F-A831-B7ED861E416F} 存证 packaging/windows/product_code.txt，UpgradeCode {1E556DBD-0F62-6654-6DAD-718C60483AB8} 未变；SHA-256 `9aec441b667c91f0234f0b71cfdab98d11e084b064b018c6e001358c7c63abc6`）。
- 状态：tag v0.9.6 与 main 已推 gitee；manifest latest=0.9.6；**Gitee Release 已上线（id 1409234，zip + MSI 双附件，匿名复核 sha 均与本地一致）**；按「只留最新版」策略 v0.9.5 Release（id 1408472）已删除（tag 保留）。
- 本版特有验证：全 workspace **370/370**（2 ignored：live 网络项；v0.9.6 批次新增 +6：父子路径一致性往返 / disable 空口令放行但结果路径必填 / GUI 启动不受影响 / 接管存亡裁决×3）；clippy 零告警；zip/MSI 双附件匿名复核 sha 均一致。
- 待真人验收（本版新增）：⑮ **开机自启回执可见性**——设置页开启「无人值守：开机后自动登录本机并启动本程序」→ UAC 授权 → 状态行应出现「已开启：开机计划任务与自动登录均已生效」且开关翻转为开（v0.9.5 及以前无任何反馈）；关闭 → 状态行出现关闭结果且开关翻转；UAC 取消时如实提示未开启；沿承 v0.9.0 批次 ⑩（重启验证）与凭证登录批次 ⑬⑭。
- 未覆盖（自动测试不可替代）：沿承全部真人走查项（⑮⑭⑬⑫⑪ + ⑦~⑩ + v0.7.1 七条 + v0.7.0 HDR 五条 + v0.8.0 五用例）；MSI 安装/卸载链真机；MSI 代码签名（RK-05 待证书）。本机进程沙箱无法运行 GUI 子系统进程，exe 级 e2e 与 GUI 冒烟待真机补做。

## 追加批次记录（登录端口链路修复，2026-12-05，非发布制品）

- 背景：登录/连接链缺陷复核——自定义端口主机（静态主机登记的 NAT 外部端口，或手工改过 config.port 的主机）上「有画面但键鼠标失效、数秒后断、凭证登录永远等不到回执」。
- 根因：① 客户端把「本端首选绑定端口」（bind_port，NAT 对称性用途）当成「对端端口」——输入/keepalive/凭证登录/重启指令全部发往 48010（runtime.rs input_target + ui.rs input_target 两处硬编码）；② 主机恒绑默认端口，无视设备宣告端口 config.port——宣告 X 端口却监听 48010，对端按宣告端口全部连不上。
- 修复：session_peer_port / host_listen_port 两个纯函数（+2 单测）——客户端对端端口 = 本次握手端口（0 回落默认），主机监听 = 宣告端口（默认端口时保留 HT_TEST_PORT 测试钩子）；状态行显示真实端口。
- 门禁：全 workspace **372 passed / 0 failed / 2 ignored**；clippy 零告警。
- 待真人验收：⑯ **静态主机自定义端口 / NAT 转发全链**——登记一台非 48010 端口的主机（真 NAT 外部端口或本机改 config.port）：连接后画面正常、键鼠实时生效、会话不断；该主机停在 RDP/登录界面时引导卡凭证登录应数秒内收到回执（不再 30s 超时）；改过 config.port 的主机重启后，识别码行显示的端口与 mDNS 宣告、实际监听三者一致。


## 本轮制品记录（v0.9.7，2026-12-05）

- 文件：`dist/hermitix-twin-v0.9.7-win64-portable.zip`（v0.9.7 登录端口链路修复版）
- 内容：主程序 + GTK4/VC 运行时闭包 DLL + schema/pixbuf，ZIP 根目录 `hermitix-twin-0.9.7-win64/`。
- ZIP 大小：18,887,158 字节。
- SHA-256：`835d6b66fd463411e3e1286d814db8a059cda920f24627f456a044eaa4b46472`。
- MSI：`dist/hermitix-twin-v0.9.7-x64.msi`（15,037,148 字节；scripts/build_msi.sh 构建；per-user、可选安装位置；未签名，RK-05 待证书；ProductCode {461B6038-BD6C-4E4B-B39F-7C6163DBC509} 存证 packaging/windows/product_code.txt，UpgradeCode {1E556DBD-0F62-6654-6DAD-718C60483AB8} 未变；SHA-256 `6d250873b1e6e4d54c90e0a6c86084c033f9b2278bfcd3ea70c2aa9aa9e7ee95`）。
- 状态：tag v0.9.7 与 main 已推 gitee；manifest latest=0.9.7；**Gitee Release 已上线（id 1409409，zip + MSI 双附件，匿名复核 sha 均与本地一致——MSI 复核首次遇 curl 35 网络瞬断，重试通过）**；按「只留最新版」策略 v0.9.6 Release（id 1409234）已删除（tag 保留）。
- 本版特有验证：全 workspace **372/372**（2 ignored：live 网络项；v0.9.7 批次新增 +2：session_peer_port 零值回落、host_listen_port 自定义端口透传）；clippy 零告警；zip/MSI 双附件匿名复核 sha 均一致。
- 待真人验收（本版新增）：⑯ **静态主机自定义端口 / NAT 转发全链**——登记一台非 48010 端口主机（真 NAT 外部端口或本机改 config.port）：连接后画面正常、键鼠实时生效、会话不断；该主机停在 RDP/登录界面时引导卡凭证登录应数秒内收到回执（不再 30s 超时）；改过 config.port 的主机重启后，识别码行显示的端口与 mDNS 宣告、实际监听三者一致。
- 未覆盖（自动测试不可替代）：沿承全部真人走查项（⑯⑮⑭⑬⑫⑪ + ⑦~⑩ + v0.7.1 七条 + v0.7.0 HDR 五条 + v0.8.0 五用例）；MSI 安装/卸载链真机；MSI 代码签名（RK-05 待证书）。本机进程沙箱无法运行 GUI 子系统进程，GUI 冒烟与 exe 级 e2e 待真机补做。

