# 交接：双机等同 e2e 半自主完成 + 调试开关族

## 1. 任务目标

在同一物理机两个隔离桌面上分别运行主机实例与客户端实例（双机等同形态），完成 e2e 连接段验证：客户端发现主机 → 配对码登录 → 握手 → 确认流链启动。前置目标是建立不依赖真人走查的自主验证通道（环境隔离 + 自动取码）。

## 2. 完成范围

- ✅ `HT_ALLOW_MULTI` 多开缺口修复（根因：GApplication 主实例语义吞第二实例）
- ✅ 双实例隔离桌面部署链（启动器 + 环境变量注入）
- ✅ 配对码自动取码通道（`HT_DUMP_PIN` 落盘 pin.txt）
- ✅ 配对码轮换暂停开关（`HT_PIN_STATIC`，调试模式防 60s 轮换与 e2e 赛跑）
- ✅ 双实例并存实测通过（主机 40904 + 客户端 20056，mDNS 48010 TCP LISTENING + UDP 广播）
- ✅ IDD 虚拟显示驱动集成设计文档（锁屏可见桌面的产品路径）
- ❌ 客户端 UI 连接点击链（advisor 视觉定位死循环 + HID 投递 unverifiable）

## 3. 关键改动与决策

| 项 | 决策 | 理由 |
|---|---|---|
| 多开根因修复 | `ApplicationFlags::NON_UNIQUE` | GTK D-Bus 转 activate 首实例后第二进程秒退；加标志零新依赖 |
| 取码通道 | 环境变量 `HT_DUMP_PIN` 生效，写数据目录 pin.txt | advisor 视觉定位不可靠（反复给同一坐标 1208,162），读屏任务一律判「已完成」不吐数字——转文件副作用通道 |
| 轮换暂停 | `HT_PIN_STATIC` 只暂停 ticker 自动轮换，手动「刷新配对码」按钮仍可用 | e2e 时序与 60s 轮换赛跑：Read 到的码可能已在轮换后失效 |
| 投递验证 | HID 事件投递一律视为 unverifiable，不重试叠加 | type_text/press_key 返回 unverifiable_effect，错误重试致 PIN 12 位——正确做法是副作用校验（文件/日志）而非盲投 |
| launcher 格式 | 必须 CRLF | cmd.exe 对 LF-only 批处理 goto/label 跳飞（2026-12-01 e2e 实证） |

提交链：`a88c335`（NON_UNIQUE + e2e 脚本骨架）→ `a1836a2`（HT_DUMP_PIN + HT_PIN_STATIC + 设计文档），均已推 gitee main。

## 4. 验证方式及结果

- 门禁：`cargo test --workspace --all-targets -- --test-threads=1` → twin 108/0/2 全过（含新单测 `dump_host_pin_writes_pin_file_when_enabled`）；clippy 零告警
- 双实例并存：隔离桌面会话 7/8 内主机主机实例（PID 40904）与客户端实例（PID 20056）同时存活，48010 端口 LISTENING + UDP 广播在
- 取码通道：HT_DUMP_PIN 落盘 pin.txt 可读，内容随手动刷新更新
- 连接段：❌ 未完成——点击「连接」按钮的 advisor 定位失败后，客户端日志无新条目、host 无连接、48010 仅 LISTENING 无 ESTABLISHED，确认连接未发生

## 5. 已知限制或风险

- **advisor 视觉定位不可靠**：对纯读屏/点击任务反复给同一坐标或判「已完成」。GTK4 无原生 UIA 树（视觉定位需 advisor），本机路径下 UI 自主操作无法稳定完成
- **HID 投递无确认机制**：隔离桌面内注入的键鼠事件无回执，投递效果不可验证；叠加重试会污染输入框
- 上述是**本机自主环境**能力边界，非产品缺陷；真人走查不受影响

## 6. 未完成事项

- **双机等同 e2e 连接段**：客户端 UI 连接点击链 → 握手 → 首帧/互信 → 断线重连 → 零告警日志。已具备除点击外的全部前置条件（发现、取码、端口、双实例），只差 UI 交互段
- **F-LOGIN-UNLOCK 实施**（设计已定稿 `docs/研发实施/设计-IDD虚拟显示驱动集成.md`）：
  - R1 保持登录状态（A1：`ES_DISPLAY_REQUIRED` 30s 续期，无驱动依赖，可立即动码）
  - R3 一键重启 + 开机自启动（可配置选项，默认关）
  - R2 连接时一次性代打（VHF 驱动，需 EV+attestation 签名链）
  - P1/P2 锁屏可见桌面（IDD 驱动，依赖 RK-05 证书）

## 7. 后续接手所需上下文

- launcher：`D:\ht_dual_test\launch_host.cmd` / `launch_client.cmd`（CRLF，注入 HT_ALLOW_MULTI/HERMITIX_DATA_DIR/HT_SHOW_LOOPBACK/HT_DUMP_PIN/HT_PIN_STATIC；不入库属测试环境）
- 隔离桌面：WorkBuddy computer-use 会话 7/8（桌面操控）
- 配对码：读隔离数据目录 pin.txt（HT_DUMP_PIN 生效时）
- 删除进程必须 PowerShell `Stop-Process`（Git Bash kill 对 Win32 无效）
- 门禁记忆：twin 108/0/2 为当前基线；hermitix-core 32、其余 crate 21 等数字随功能增长