# 交接 — 凭证登录「踢出 RDP 占用 + 登录成功」（2026-12-04）

## 1. 任务目标
用户在上轮（v0.9.2 修「口令通过后交还控制台」）后复测：「登录还是不行，我要的是可以把 rdp 登录踢出登录状态，并且当前登录能够登录成功」。补充确认事实：主机 v0.9.2+、占用方是 **mstsc**（被踢断不会自动重连）、点发送后**没有看到明确的回执显示**。目标：口令校验通过 = 占用控制台的远程会话被**注销**（踢出登录状态）+ 被挤走的本机桌面接回控制台 + 画面续推；且回执必须可见。

## 2. 完成范围
- 只读审计：上轮交接的控制台接管链（WTS 枚举 → 目标会话裁决 → tscon → 回执）与「回执不可见」的可能路径（tscon 无超时挂起 / 回执路由）。
- 代码修复（winsession.rs）：接管计划升级为「接回 + 注销踢出」两步；tscon 改带超时执行；裁决规则新增「远程断开会话不作接管目标」。

## 3. 关键改动与决策
- **踢出登录状态 = 注销，不是断开**：`tscon <target> /dest:console` 只把原控制台持有者挤到**断开态**（仍登录着、mstsc 随时可重连）。用户要「踢出登录状态」，故对「占着控制台且是远程会话（WTSIsRemoteSession）」补 `WTSLogoffSession`（bWait=false，立即返回、系统侧强制结束该会话进程，无保存提示——这正是「踢出」的语义）。
- **`TakeoverPlan{reattach, kick}` 纯函数裁决**（`plan_console_takeover`，4 单测）：reattach 沿用并强化 `pick_reattach_target`——同账号**本地**断开会话优先（本进程优先），**远程断开会话一律不作接管目标**（把它接上控制台与「踢出 RDP」目标相反）；kick = 占控制台的远程会话，**且绝非接管目标、绝非本进程自己的会话**（app 若就跑在被接管的远程会话里，注销它=注销自己——那种形态由回执如实告知，不硬踢）。
- **执行序**：先 `tscon` 接回（控制台上始终有会话），再注销被挤走的远程占用方；接回失败即整体失败（实话实说，不去注销一个还有用的占用方）。注销失败（非管理员/权限不足）不阻断——桌面已恢复，回执注明「仍为断开态可重连」。
- **回执可见性护栏**：`tscon` 外部命令改 `run_command_with_timeout`（10s 超时即 kill）——旧实现无超时，tscon 在会话切换/挂起等异常环境若永不返回，主机校验线程挂着不放、回执永不到达，客户端只能等 30s 超时（用户观感「没有回执」）。`WTSLogoffSession` bWait=false 无挂起风险。
- UI 引导卡 RdpRemote/SecureDesktop 步骤文案同步：「发送凭证登录」= 校验通过后注销占用控制台的远程会话（踢出登录状态）+ 接回本机桌面。

## 4. 验证方式及结果
- 新增单测 4 个（`plan_console_takeover` 四路径：接回本进程+注销占用方 / app 在远程会话内时绝不注销自己 / 本地真锁屏不动任何会话 / 只注销占控制台的远程会话），winsession 16/16。
- 真实 WTS FFI 对拍（沿用上轮用例）：枚举含 remote 字段，实机通过。
- 门禁：全 workspace **364 passed / 0 failed / 2 ignored**；clippy 零告警；release-profile twin 全绿。

## 5. 已知限制或风险
- **注销远程会话需要权限**：只会话归属者/管理员可 `WTSLogoffSession`。app 以普通用户身份运行且占用方是**别的账号**时注销失败——回执如实说明（桌面接回仍成功，占用方退化为断开态）。
- app 跑在**被接管的远程会话内**（用户在 RDP 会话里启动的应用）：本批不硬踢自己，回执如实告知「应用在被接管的远程会话内，推流随本会话断开而停止——请在主机本地重新启动应用（或改用开机自启无人值守形态）」；该形态的「应用随控制台恢复自重启」未做（需 SYSTEM 级 CreateProcessAsUser 投递，属后续分期）。
- 主机无任何已登录会话（停在登录界面无人登录）：仍无目标可接回，如实引导（AutoAdminLogon 重启链）。
- 未做实机验证：本机无法安全构造 mstsc 占用现场（自 RDP 本机会把当前控制台会话挤断，具破坏性），踢出/接回的真机行为待用户双机复测。

## 6. 未完成事项
1. **双机真人复测**（决定性）：主机被 mstsc 占用 → 观看端连接 → 引导卡输主机账号口令 → 期望回执「口令已通过主机校验；已执行 tscon N /dest:console（会话交还控制台）；已注销占用控制台的远程会话 M（踢出登录状态）」→ mstsc 那一端被注销（需重新登录才能再连）、主机物理屏出现本机桌面、观看端画面自动续推。
2. 若复测仍「没有回执」：取主机侧日志两行（`收到凭证登录请求（user），正在主机本地校验…` / `凭证{结论}：{detail}`）定位链路断点（本机日志区域可见：设置页「显示日志区域」）。
3. app 在被接管远程会话内的自重启恢复（SYSTEM 级，分期）。

## 7. 后续接手所需上下文
- 代码：`crates/hermitix-twin/src/winsession.rs`（`TakeoverPlan`/`plan_console_takeover`/`pick_reattach_target`/`try_console_reattach_for`/`logoff_session`/`run_command_with_timeout`/`query_session_remote`/`enumerate_logged_on_sessions`）。
- 上轮交接：`docs/研发实施/交接-凭证登录RDP占用修复.md`（v0.9.2：交还控制台 + 采集宽限）。
- WTS API：`WTSEnumerateSessionsW`/`WTSQuerySessionInformationW`(WTSUserName/WTSIsRemoteSession)/`WTSLogoffSession`/`WTSGetActiveConsoleSessionId`；`tscon <id> /dest:console`。
