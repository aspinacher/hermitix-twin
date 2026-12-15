# UI 验收 · 历史制品记录（v0.16.20 ~ v0.16.28）

> 本件是 [UI验收清单.md](./UI验收清单.md) 的专题件（规则 23：母件 >8K 先读索引）。
> 收录 v0.16.29 ~ v0.16.30 的制品段（最新在上）。
## 本轮制品记录（v0.16.30，2026-12-15 · 驱动与远程玩游戏收尾）

- 版本要点：① 修掉「装好了却说没装上」：vmouse 安装 CLI 的提权分支调用「发完即返回」的实现（没要进程句柄、不等子进程、不读 result），驱动实际装好了但 CLI 0.2 秒退出只说「请在 UAC 点『是』」→ 改走等待+读回 ✓ 真机 2 秒完成十步全过程且 --result 落盘 ✓；② **运行模式可配**：Config.role 此前只有定义与默认值，twin 应用层从不读取（启动永远无条件开共享、界面无入口）→ 补全链路：设置页「运行模式」节 + 启动按 can_host() 决定自动共享 + apply_role_visibility 控制首屏两卡显隐 + i18n 双表 ✓；③ **采集来源可配**：新增 capture_window（标题关键字，空=整屏），window_capture 模块 EnumWindows→PrintWindow→GetDIBits→BGRA转RGBA→同规则缩放，窗口不存在时落回整屏并 warn ✓；④ 界面重设计：首屏主次修正（主动作「远程协助本机」置顶，原顺序把它压在滚动线下=「别扭」实体根因）+ 运行模式徽章 + 副标题缩短 + 配对码说明压一句 + 发现状态与设备选择同行 ✓；⑤ 修掉锁屏捕获假失败：windows-rs 的 DISPLAYCONFIG_PATH_INFO 仅 72 字节（真实 216）导致 QueryDisplayConfig 报 ERROR_INVALID_PARAMETER(87)、错误码被 return None 吞掉，误报「无法读取拓扑」半年 → 改原始字节缓冲并补 win32 错误码 ✓ 修后本机实测「锁屏捕获: 就绪（克隆拓扑）」✓；⑥ 磁盘治理（释放 88 GiB）+ 一键发版 scripts/release_one.sh。
- 验收点：设置页①组应有「运行模式」下拉（仅客户端/仅服务端/客户端+服务端）✓ 切「仅客户端」后首屏「远程协助本机」卡应消失、且不再自动开共享（真机：pin 不生成 ✓）；视频节应有「采集窗口（标题关键字，留空推整屏）」输入框 ✓；`vmouse install` 应 2 秒左右完成并打出十步全过程、退出码 0、--result 落盘 ✓；PnP 应见 ROOT\ZAKOVIRTUALMOUSE\0000 (HID) OK + Mouse 类 HID 子设备 OK + ROOT\ZAKOVDD\0000 (Display) OK ✓；`vdd info` 锁屏捕获应为「就绪（克隆拓扑）」✓。
- 门禁：cargo test 单线程 429 passed / 0 failed；clippy 0 warning；fmt exit 0。

## 本轮制品记录（v0.16.29，2026-12-15 · 修正发布缺陷：bat 随包）

- 版本要点：0.16.28 的 zip/MSI 漏 driver-fix-admin.bat（bundle 重建后 bat 丢失 ✗）；本版把「bat 落进 bundle」变成 make_windows_bundle.sh 自身职责 ✓，重新验证 zip 与 MSI 均含该入口 ✓。另 build_msi.sh 加固：wxs 写临时副本再 build（规避文件锁 WIX0001）+ 三次重试 + 自检 NUL=0 且 File 数等于 bundle 文件数。
- 验收点：解包 zip 与 decompile MSI 均应命中 driver-fix-admin（真机：MSI 内命中 1 处 ✓、exe 1 处 ✓、UpgradeCode 保持 ✓）；驱动 probe 在线、vdd available=true displays=1 ✓；selftest 五键全过 ✓。
