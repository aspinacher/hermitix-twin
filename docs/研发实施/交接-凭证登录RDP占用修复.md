# 交接 — 凭证登录「RDP 登录中主机无效」报障修复（2026-12-04）

## 1. 任务目标
用户实机报障：在远程设备列表选主机点连接后，若对方设备正处于 RDP 登录中（物理屏停在 Windows 登录界面），引导卡要求输入主机账号口令登录——「这里的登录有问题」，需解决。目标：凭证校验通过后，主机桌面应能恢复可见（免用户走到主机前输口令）。

## 2. 完成范围
- 只读审计：凭证登录全链（UI 引导卡 → 加密凭证通道 stream=3/4 → 主机 LogonUserW 校验 → 控制台交还 → 回执）+ 主机会话生命周期（capture/input/audio 三线程组）在「主机停在登录界面」环境下的行为。
- 代码修复两处（均先写失败测试再最小实现）：winsession.rs 交还控制台的**目标会话裁决与无条件尝试**；runtime.rs 主机侧**环境性采集失败的宽限重试**。UI 引导卡步骤文案随行为同步。

## 3. 关键改动与决策
- **根因一段（报障主因）**：attempt_host_login 口令校验通过后，on_secure_desktop() 为真时**直接放弃**交还控制台，只回「请本机输入口令解除锁屏」。但 RDP 占用主机时本机用户的会话只是被挤到**断开态**（桌面仍在内存），物理屏停在登录界面正是 on_secure_desktop() 为真的场景——此时 tscon 接回断开会话即恢复桌面，旧实现让凭证登录在这类主机上名存实亡。
- **pick_reattach_target(own, console_active, user, sessions) 纯函数裁决目标会话**（单测锁死）：同账号**断开**会话优先（本进程断开会话优先于其他同账号——避免「接回别的同账号会话 → 本进程会话反被踢断 → 下次再踢回」的会话乒乓）；枚举不可用（None）回落本进程会话（v0.3.6 起行为）；已在控制台且无断开会话 → None（真锁屏，调用方如实引导）。别人的断开会话绝不接回（凭证只授权输入的账号）；同账号「活动中」会话不接回（接回=踢对端下线）。
- **bare_user_name 账号归一**：域名反斜杠用户 / 用户@域 / .反斜杠用户 三种形式统一到裸账号并小写，与 WTSUserName 回报对拍——形式差异不该让用户错过自己账号的断开会话。
- **WTS 枚举**（enumerate_logged_on_sessions）：WTSEnumerateSessionsW + WTSUserName，剔除未登录会话（无账号不可对拍），缓冲 WTSFreeMemory 释放；try_console_reattach_for(user) 取代旧 try_console_reattach()（无账号裁决），attempt_host_login 校验通过**一律**尝试交还控制台（含锁屏态）。安全边界：tscon 只对「本进程会话 / 凭证账号自己的断开会话」执行，绝不接触凭证本身。
- **根因二段（host 侧对应修复）**：run_host_capture 遇截屏被拒（登录界面/会话 0/桌面被占用时 HermitixError::Capture）**当场拆会话**——凭证登录与桌面交还的恢复窗口内拆会话 = 用户观感「登录到一半连接断了」。修复：capture_failure_retryable 纯函数（Capture 类 + 宽限内 → 1s 退避重试，重建采集管线；网络/协议类不宽限，超限终断），宽限 CAPTURE_GRACE = GUIDE_FIRST_FRAME_GRACE（120s，与客户端 needs_guidance 首帧宽限同源、双边有界对齐）。
- UI 引导卡 SecureDesktop 步骤文案同步：「发送凭证登录」提前为第一步，注明「校验通过后自动尝试交还控制台（被远程会话占用时尤其有效）、失败或真锁屏才需本机输口令」。
- 决策：不改「锁屏态需本机解锁」的诚实语义（Windows 禁止向安全桌面注入输入，AutoAdminLogon 仅重启后生效）；仅补上「断开会话可接回」这条此前被漏掉的恢复路径。「无任何已登录会话」（真登录界面）仍是诚实引导（tscon 本进程会话必失败 → 如实回报，不谎称已在控制台）。

## 4. 验证方式及结果
- 新增单测 10 个（全绿）：pick_reattach_target 裁决 8（读回本进程断开会话/三种账号形式、同账号断开会话优先于本进程在控制台、本进程断开优先、真锁屏 None、枚举不可用回落、不选别人会话、忽略活动会话、账号归一）+ capture_failure_retryable 宽限语义 1 + **WTS 真实 FFI 对拍** 1（enumerate_logged_on_sessions 实机跑通：当前已登录会话在枚举结果中且账号名与 WTSUserName 直查一致——指针遍历/UTF-16 还原/WTSFreeMemory 的 unsafe 代码真实验证）。
- 全量门禁：cargo test --workspace --all-targets -- --test-threads=1 → **356 passed / 0 failed / 2 ignored**（基线 347 + 9），clippy 零告警。
- 未做：真机双机走查（需用户实机：一台被 RDP/远控软件占用停登录界面的主机 + 观看端）。

## 5. 已知限制或风险
- 锁屏态（本进程会话就是控制台、无同账号断开会话）：仍只能本机输口令——Windows 安全边界，回执如实说明。
- 主机无任何已登录会话（停在登录界面无人登录）：tscon 无目标，如实引导；无人值守自动进入桌面仍走「开机自启」（AutoAdminLogon）链，与本修复互补。
- app 跑在会话 0（计划任务以 SYSTEM 运行时）：tscon 接回同账号断开会话可恢复物理屏桌面，但 app 自身仍在会话 0 无法截屏——该形态下的推流恢复不在本修复范围（回执如实叙述发生了什么）。
- tscon 权限：只会话归属者/管理员可用；权限受限时如实回报（不改写注册表）。

## 6. 未完成事项
1. 真机双机走查（见 UI 验收清单批次 ⑪）：主机被 RDP/远控占用停登录界面 → 观看端引导卡输主机账号口令 → 主机桌面恢复、画面自动续推。
2. 会话 0 形态的推流恢复（若用户实际用 ONSTART+SYSTEM 无人值守形态，需单独评估 app 随会话恢复的重启策略）。

## 7. 后续接手所需上下文
- 代码索引：crates/hermitix-twin/src/winsession.rs（pick_reattach_target / bare_user_name / LoggedOnSession / enumerate_logged_on_sessions / query_session_user / try_console_reattach_for / tscon_to_console / attempt_host_login）；crates/hermitix-twin/src/runtime.rs（CAPTURE_GRACE / capture_failure_retryable / run_host_capture 的 Err 分支）。
- 协议与既有链：凭证通道 stream=3/4（secure.rs CredFlow）、回执 LoginReport、客户端看门狗宽限（stall_watchdog_paused / video_stall_reason，v0.7.1）。
- 对照文档：docs/研发实施/交接-五项报障修复-v0.7.1.md（登录健壮化三层）、docs/研发实施/交接-保持登录状态R1.md、docs/研发实施/设备互信机制设计.md。
