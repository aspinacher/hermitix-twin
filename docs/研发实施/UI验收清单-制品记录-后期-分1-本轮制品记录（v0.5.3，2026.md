# UI验收清单-制品记录-后期（分1/2 · 本轮制品记录（v0.5.3，2026）

> 按规则 22（单文档 ≤15,000 UTF-8 字节）拆出。母文件为索引。

# UI 验收清单 · 制品与批次记录（制品记录-后期）

> 自 `UI验收清单-制品记录存档.md` 拆出（规则 22）。

## 本轮制品记录（v0.5.3，2026-12-02）

- 文件：`dist/hermitix-twin-v0.5.3-win64-portable.zip`（v0.5.3 断开重连看不到设备修复 + 静止桌面新观看端黑屏修复版）
- 内容：39 文件（主程序 + GTK4/VC 运行时闭包 30 DLL + schema/pixbuf），ZIP 根目录 `hermitix-twin-0.5.3-win64/`（打包时断言）。
- ZIP 大小：18,708,353 字节。
- SHA-256：`e202ad51418abb5932eb9f99653ce25e3a4e1b83e7753c71c50bb001eb958a95`。
- MSI：`dist/hermitix-twin-v0.5.3-x64.msi`（14,693,004 字节；scripts/build_msi.sh 构建、wixpdb 生成即删；per-user、可选安装位置；未签名，RK-05 待证书；ProductCode {A582AAED-3BB9-4592-B556-E75AE9F1EA97} 存证 packaging/windows/product_code.txt，UpgradeCode {1E556DBD-0F62-6654-6DAD-718C60483AB8} 未变；SHA-256 `1171bb3adb548c53367dbf4c4b4b4bbb8aa63db6a00088d7c100518e9229769a`）。
- 状态：tag v0.5.3 与 main 已推 gitee（97c53eb requery 修复+e2e / a8694df bump 0.5.3 / a2a8b04 e2e 时限加固 / cd48308 静止桌面保活帧 / 53620f7 manifest 与发布记录 / 618337a 匿名复核记录）；manifest latest=0.5.3；**Gitee Release 已上线（id 1396750，zip + MSI 双附件，匿名复核 sha 均与本地一致）**；按「只留最新版」策略 v0.5.2 Release（id 1394267）已删除（tag 保留）。
- 本版特有验证：全 workspace **78/78**（2 ignored：live 网络项）；新版工具链 clippy 零警告；release.sh 测试门禁（`--test-threads=1`）连跑两轮全绿（43.19s / 43.09s）；新增跨进程 e2e 两例（活对端 last_seen 刷新 / 猝死对端不被缓存重放复活）+ `standby_refresh_due` 节拍单测。
- 未覆盖（自动测试不可替代）：双机真人走查见顶部「v0.5.3 待真人验收项」；D56–D78 既有 GTK 走查、双机首帧/发现稳定性、Tier1 D3D-aware 实体 GPU、远端按键注入、CPU 路径原生 4K 实测、MSI 代码签名（RK-05 待证书）。

## 追加批次记录（静态主机 F-DIS-003，2026-12-04，非发布制品）

- 背景：v0.8.0 发版后的**代码追加批次**（未重打包 zip/MSI）。补 v0.4.5 起「跨网段主机不再可达」记录在案的需求空白：设置页高级「静态主机」手工登记（v0.4.4 交接既定补法，不回退到表单行）。
- 内容：设置页「静态主机」分区（地址[可带 :端口，缺省 48010] + 可选名称，添加/删除即时持久化，上限 16 台，去重刷新名称）；登记后进入「远程协助他人」下拉（📌 标注），选中即按登记端口连接；`Runtime::start_client` 增端口参数（0=协议默认端口）。
- 改动层：`hermitix-core` config（`StaticHost` / `static_hosts` serde default 空 / `parse_static_host` 纯函数[IP/域名/IPv6 + 可选端口，非法输入显式报错] / `add_static_host` 去重+上限拒绝 / `remove_static_host` 幂等）→ `hermitix-twin` runtime（`start_client` host_port 参数，三处测试调用点同步）→ ui（`COMBO_STATIC_PREFIX` + `static_combo_id`/`parse_static_combo_id` 纯函数 + 下拉合并静态主机[与发现条目同址去重] + combo changed 静态分支装配 selected_host + 设置页分区增删 UI + 签名函数纳入静态主机）+ i18n zh-CN/en 双表 `sec.static`。
- 兼容性：旧配置 JSON 缺 `static_hosts` 字段经 serde default 补空列表，零迁移；信任判定恒按长期公钥与地址无关，静态主机与发现主机握手/互信链完全同构。
- 门禁：全 workspace **333 passed / 0 failed / 2 ignored**（新增 core 4 + ui 2）；clippy 零告警。
- 待真人验收（GTK 层，解压制品实测）：⑦ **静态主机**——设置页添加 `10.x.x.x:端口` 与非法输入（空地址/超范围端口/URL）红字即时拒绝；登记后下拉出现 📌 条目，选中输入配对码可跨网段连接（对端经 Tailscale 等隧道实测）；删除条目后下拉即时移除；与在线发现主机同址时下拉不重复出现。

## 追加批次记录（保持登录状态 R1，2026-12-04，非发布制品）

- 背景：F-LOGIN-UNLOCK §9.3 R1 产品功能（用户裁定「保持登录状态这个功能是要做的」）应用层 A1 档落地——不依赖 RK-05 EV 证书，无驱动。
- 内容：① 新增 'hermitix-capture::power::ScreenSaverOff' 屏保守卫（SPI_SETSCREENSAVEACTIVE=FALSE + SPI_SETSCREENSAVERTIMEOUT 拉大双保险，进入读原值、退出恢复，读不到按保守默认 + Warn）；② 常亮/屏保守卫生命周期上移到 host 线程启动处（accept 循环外），覆盖「等连接」+「推流中」两段——此前仅在握手成功后生效，等连接期间照样锁屏掉登录；每会话重复申请移除（屏保原值会被二次读到的禁用态覆盖致恢复失效）；③ 设置页常规分区新增「保持被控端登录状态」开关（暴露此前无 UI 入口的既有 keep_display_awake 字段，默认开）+ 切换即时持久化与日志。
- 边界（诚实口径）：只压「无操作触发屏保→锁屏」路径；用户主动 Win+L、组策略计算机不活动限制、第三方锁屏工具不覆盖；SPI 写被企业策略拒绝时仅日志不阻断会话。
- 门禁：全 workspace 全绿（capture 19/0、twin 108/0/2），clippy 零告警。
- 待真人验收：⑧ **R1 保持登录状态**——设置页开启该开关 → 开启远程协助（主机模式）→ 闲置 30 分钟不碰键鼠：屏幕不锁、不进屏保、显示器不熄；关闭主机模式后屏保/电源策略恢复（到系统设置-电源与屏保处核对原值复原）；关闭该开关后闲置按本机策略锁屏；组策略机器上开启时该开关仍生效或明确降级日志。

## 追加批次记录（一键重启 R3，2026-12-05，非发布制品）

- 背景：F-LOGIN-UNLOCK §9.3 R3 产品功能第一项（用户裁定：不做远程开机/WoL，只做一键重启 + 开机自启，均可配置、默认关、开启前强告知）。本批次交付「一键重启」；「开机自启」（auto_boot_start 字段已预留）未实施。
- 内容：协议层 stream=8 主机指令 / stream=9 指令回执双向流（复用会话密钥 input_key/av_key 域，AAD 绑定 session+epoch+stream+seq 防重放）+ hostcmd 执行器（ExitWindowsEx EWX_REBOOT|EWX_FORCE，失败回落 shutdown /r /t 0；先回执后执行）+ 观看页底条 destructive-action 按钮（设置页「允许观看端重启本机」开关默认关、显隐跨页同步）+ MessageDialog 二次确认 + 回执落状态行/日志；断开重连由既有退避链自动承接。
- 门禁：全 workspace **340 passed / 0 failed**（transport 22/0 含新指令流往返+重放拒绝测试；hostcmd 3 单测）；clippy 零告警。
- 待真人验收：⑨ **R3 一键重启**——双机互联后：设置页默认关时观看页无重启按钮；开启开关后按钮出现（destructive 红色）；点击弹二次确认（说明强制重启不保存）；确认后主机回执「正在重启」并真实重启；观看端断开后按退避链自动重连成功；主机端拒绝（开关被远端关闭/非 Windows）时观看端显示 Unsupported 提示；会话未建立时点击按钮提示指令通道不可用。

## 追加批次记录（开机自启 R3 后半，2026-12-05，非发布制品）

- 背景：F-LOGIN-UNLOCK §9.3 R3 第二项（用户裁定维持「按需提权」路线）：无人值守场景下被控机重启后自动登录桌面并拉起本应用。与 R1 保持登录状态、一键重启构成无人值守恢复链。
- 内容：新模块 autostart（schtasks ONSTART 计划任务 /RL HIGHEST + Winlogon AutoAdminLogon 三件套 + DefaultPassword，与系统 netplwiz 同机制）+ 按需提权链（ShellExecuteW runas 拉起自身 --autostart-apply 子命令，GTK 前分流绝不建窗；口令经 tmp 暂存读后即删，不进命令行/config/日志/备份）+ 设置页开关（默认关、真实态以系统为准）+ 口令收集对话框（强告知：注册表可读边界）+ 结果文件轮询（UI 线程零阻塞）。
- 实测修复：shell_run 只看 spawn 不看退出码的判定缺陷（schtasks /Query 任务不存在也返回 true）——按 status.success() 判定。
- 门禁：全 workspace **347 passed / 0 failed**（autostart +7 单测）；clippy 零告警。
- 待真人验收（需真实重启）：⑩ **R3 开机自启**——默认关时无副作用；开启弹 UAC 与口令对话框（含强告知文案）；开启后 schtasks 出现 HermitixTwin-AutoBoot、Winlogon 出现 AutoAdminLogon=1；重启机器自动登录到桌面且应用启动（上次主机模式为开时自动恢复共享）；关闭后清 Winlogon 四项（含口令）与计划任务；UAC 取消时如实提示未开启；口令为空/账号为空时红字拒绝提交。

## 追加批次记录（凭证登录 RDP 占用修复，2026-12-04，非发布制品）

- 背景：用户实机报障——选远程设备点连接后，若对方设备在 RDP 登录中（物理屏停在 Windows 登录界面）需输主机账号口令登录，「这里的登录有问题」：口令校验通过后主机桌面不恢复，只提示「请本机解锁」，远程登录名存实亡；主机侧另有「登录到一半连接断了」现象（截屏被拒不拆宽限会话）。
- 内容：① winsession attempt_host_login 口令校验通过后**一律**尝试把桌面交还控制台（含锁屏/安全桌面态——旧实现在该态直接放弃）：新增 pick_reattach_target 纯函数裁决目标会话（同账号**断开**会话优先、本进程断开会话优先于其他同账号[防会话乒乓]、枚举不可用回落本进程会话、已在控制台且无断开会话 → None 如实引导）+ bare_user_name 账号归一（域反斜杠用户 / 用户@域 / .反斜杠用户 三形式）+ WTS 枚举（WTSEnumerateSessionsW + WTSUserName，剔除未登录会话，别人的会话绝不接回）；try_console_reattach_for(user) 取代旧 try_console_reattach()。② runtime run_host_capture 环境性采集失败（HermitixError::Capture：登录界面/会话 0/桌面被占用时截屏被拒）在 CAPTURE_GRACE（=GUIDE_FIRST_FRAME_GRACE 120s）内 1s 退避重试**不拆会话**（凭证登录/交还控制台的恢复窗口内拆会话 = 用户观感「登录到一半连接断了」）；网络/协议类错误不宽限、超限终断；capture_failure_retryable 纯函数 + 单测。③ UI 引导卡 SecureDesktop 步骤文案同步（凭证登录提前为第一步，注明自动交还控制台、失败或真锁屏才需本机输口令）。
- 决策：锁屏态（无断开会话可接回）保持诚实语义——Windows 禁止向安全桌面注入输入，AutoAdminLogon 仅重启后生效；只补「断开会话可接回」这条此前漏掉的恢复路径。无人值守「无任何已登录会话」形态仍走开机自启链（tscon 无目标时如实回报，不谎称已在控制台）。
- 门禁：全 workspace **356 passed / 0 failed / 2 ignored**（新增 10 单测：reattach 裁决 8 + 采集宽限 1 + WTS 真实 FFI 对拍 1）；clippy 零告警。
- 待真人验收：⑪ **凭证登录 RDP 占用**——主机被 RDP/远控软件占用（或本机会话被挤到断开态、物理屏停在登录界面）→ 观看端连接后引导卡输入主机账号口令发送 → 主机回执「口令已通过主机校验；已执行 tscon …（会话交还控制台）」→ 主机物理屏桌面恢复、观看端画面自动续推；口令错误按 M4-D 三次失败锁定逻辑提示；主机真锁屏（无断开会话可接回）时回执如实引导本机解锁、不谎称成功；主机停在登录界面且无任何已登录会话时如实告知（不假称已在控制台）。
