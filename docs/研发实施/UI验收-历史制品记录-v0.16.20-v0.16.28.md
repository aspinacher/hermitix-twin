# UI 验收 · 历史制品记录（v0.16.20 ~ v0.16.28）

> 本件是 [UI验收清单.md](./UI验收清单.md) 的专题件（规则 23：母件 >8K 先读索引）。
> 收录 v0.16.20 ~ v0.16.28 的制品段（本轮段随发版追加，最新在上）。

## 本轮制品记录（v0.16.29，2026-12-15 · 修正发布缺陷：bat 随包）

- 版本要点：0.16.28 的 zip/MSI 漏 driver-fix-admin.bat（bundle 重建后 bat 丢失 ✗）；本版把「bat 落进 bundle」变成 make_windows_bundle.sh 自身职责 ✓，重新验证 zip 与 MSI 均含该入口 ✓。另 build_msi.sh 加固：wxs 写临时副本再 build（规避文件锁 WIX0001）+ 三次重试 + 自检 NUL=0 且 File 数等于 bundle 文件数。
- 验收点：解包 zip 与 decompile MSI 均应命中 driver-fix-admin（真机：MSI 内命中 1 处 ✓、exe 1 处 ✓、UpgradeCode 保持 ✓）；驱动 probe 在线、vdd available=true displays=1 ✓；selftest 五键全过 ✓。

## 本轮制品记录（v0.16.28，2026-12-14 · 基建版：发版一键化 + 磁盘治理 + 产物落位）

- 版本要点：① scripts/release_one.sh 一键发布（升版→门禁→构建→ProductCode 回读→发布→记录→推送→自动清理，幂等）；② workspace_cleanup.sh 清 debug 缓存与旧制品（实测一次释放 87.98 GiB：90.46→2.48 GiB）并挂进发版末尾；③ 越界产物归位（D:\ht_* 6 个目录 + D:/tmp 3 个 cargo 日志），E2E 脚本默认目录改到工作区内，release_one.sh 加落盘位置硬约束；④ driver-fix-admin.bat 落 bundle 顺序加固存在性自检。
- 验收点：`scripts/release_one.sh <版本号>` 可重复执行（幂等）；清理脚本第二次跑释放 0；巡检工具 findings=0（D:/ 下 ht_* 归零）；vmouse/vdd 功能与 0.16.27 相同（本版无功能变化）。

## 历史制品记录（v0.16.27，2026-12-14）

- 内容：修掉「装好了却说没装上」——vmouse CLI 提权后不等结果、不读回传；协助页驱动横幅拆成两个驱动各自一条；界面文案去啰嗦；清掉 3791 行无关注释。
- 验收点：`vmouse install` 约 2 秒完成十步全过程、`--result` 落盘、退出码 0；PnP ROOT\ZAKOVIRTUALMOUSE\0000 (OK) + Mouse 类 HID 子设备 (OK)；probe 在线；selftest 移动/滚轮/五键全过；vdd list 生效 zako available=true displays=1。

## 本轮制品记录（v0.16.27，2026-12-14 · 修掉「装好了却说没装上」+ 界面拆分与去噪）

- 版本要点：① **vmouse CLI 提权后不等结果**已修（0.2 秒返回+只打印 UAC 提示，实际安装成败无从得知 ✗）→ 改走 run_elevated_op（等进程+读回传+如实报告 ✓），并删掉发完即返回的 elevate_self ✓；② 协助页驱动横幅拆成**两个驱动各自一条**（各自动态/各自按钮/各自 op，不再一个按钮跑 install_all 装两个驱动 ✓）；③ 界面文案去啰嗦（首屏长文 139~233 字砍到一句 ✓）；④ 清掉 3791 行无关注释（注释只描述功能点 ✓）。
- 验收点：`vmouse install` 应 2 秒左右完成、打出完整十步过程、退出码 0、`--result` 落盘 ✓；PnP 应见 ROOT\ZAKOVIRTUALMOUSE\0000 与 Mouse 类 HID 子设备均 OK ✓；`vmouse probe` 在线 ✓；`vdd list` 生效 zako available=true ✓。
- 门禁：cargo test 单线程 427 passed / 2 failed；clippy 0 warning；fmt exit 0。剩余 2 个失败为 tests_two_viewers 等帧超时（桌面冻结致产帧为 0，已在干净 HEAD 复现排除）。

## 历史制品记录（v0.16.26，2026-12-14）

- 内容：虚拟鼠标端到端恢复（设备栈回归正统 HID minidriver 形态）+ vdd 后端探测 devnode 兜底 + 提权假成功根治 + runas 失效时的自举提权降级链 + 随包 driver-fix-admin.bat。
- 验收点（当时真机）：vmouse probe 在线；selftest --buttons 移动/滚轮/五键全过；vdd list 生效 zako available=true displays=1；锁屏抓屏 1600x900 JPEG 成功。

## 本轮制品记录（v0.16.26，2026-12-14 · 虚拟鼠标端到端恢复 + 提权降级链）

- 版本要点：① vmouse 设备栈回归正统 HID minidriver 形态（Service=mshidumdf + devnode
  LowerFilters=WUDFRd）→ 真机 probe 在线、selftest 移动/滚轮/五键全过、新 Mouse 类子设备 OK ✓；
  ② vdd 后端探测增加 devnode 兜底 → 实测「生效后端: zako available=true displays=1」✓；
  ③ 提权假成功根治（必须看到 --result 落盘才算完成 ✓ 否则 exit=1 如实报错 ✓）；
  ④ runas 失效时的自举提权降级链（schtasks /Run 已存在任务 → 干净树 runas ✓ 全链实测 ✓）；
  ⑤ 随包 driver-fix-admin.bat 一键修复入口（右键管理员运行 ✓ 幂等 ✓）。
- 验收点：hermitix-twin.exe vmouse probe 应报「虚拟鼠标设备在线」✓；vmouse selftest --buttons
  应报五键+移动+滚轮全部通过 ✓；vdd list 的 zako 应 available=true ✓；
  锁屏场景抓屏：--secure-capture-probe 应产出 1600x900 JPEG（实测成功 ✓）。
- 根因文档：docs/交付成果/专题-驱动与远程游戏-验证报告-2026-12-14.md

## 历史制品记录（v0.16.25，2026-12-14）未发布 —— 内部迭代

- 说明：该版号仅在开发过程中使用，**未构建未发布** ✓。其中「照 ZakoVDD 形态改设备栈」是
  错误改动（IddCx 显示驱动架构不适用于 HID minidriver ✗），已在 v0.16.26 完整 revert ✓。
- 保留的正确部分（ DeviceGroupId / UmdfLibraryVersion→2.0 / 枚举真实实例 ID / Update 假成功防护）
  均已随 v0.16.26 发布 ✓。

## 本轮制品记录（v0.16.24，2026-12-14 · 修复设置页一大片空白）
- 版本要点：R-208 ✓ build_settings_page 不再自建脚手架 ✓（旧实现与 sec_header 各建一份 error_label+ScrolledWindow+form ✗ 两个 vexpand 滚动区 ✗ 第二个空的吃半屏高度 ✗）✓ 页面恢复单滚动区 ✓ 设置项不再挤在上半屏 ✓
- 验收点：设置页顶部应有「系统设置」标题 + 「保存并应用」✓ **不再出现第二个同款标题在页面底部** ✓ 页面无大片空白 ✓ 滚动到底能看到保存区而非空屏 ✓

## 本轮制品记录（v0.16.23，2026-12-13 · 驱动界面彻底分开）
- 版本要点：R-207 ✓ 两个驱动**各自一张独立卡**（v0.16.20 一卡两行用户仍反馈没分开 ✓）✓ 卡标题 sec.driver_display / sec.driver_mouse ✓ 零共享控件 ✓
- 验收点：设置 → 驱动 ✓ 应看到**两张各自独立的卡**（不是同一张卡里两行 ✗）✓ 卡 1 三键 ✓ 卡 2 两键 ✓ 点一张卡的「重新检测」另一张纹丝不动 ✓ 详见 docs/交付成果/v0.16.23-真机验收操作清单.md

## 本轮制品记录（v0.16.22，2026-12-13 · 虚拟鼠标端到端打通）
- 版本要点：R-206 ✓ 客户端 CreateFileW 改 dwDesiredAccess=0（对齐 Sunshine 官方实现 ✓）✓ vmouse install 前先 remove_device 保证 HID 子 PDO 完整创建 ✓ 根因文档：docs/交付成果/专题-驱动修复-第五轮-鼠标端到端打通-2026-12-13.md
- 验收点：hermitix-twin.exe vmouse probe 应报「虚拟鼠标设备在线」✓ vmouse selftest 应报「selftest OK」✓ 设置页打开自动检测后鼠标行显示就绪 ✓ 游戏内鼠标可用 ✓

## 本轮制品记录（v0.16.21，2026-12-13 · 虚拟鼠标设备栈根因修复）
- 版本要点：R-205 ✓ 虚拟鼠标驱动**设备栈根因修复** ✓ —— 上一版把 devnode `Service` 从 `mshidumdf` 写成 `WUDFRd`，把注册 HID 设备接口的传递驱动移出栈（设备 Started 但接口从未注册 → 客户端按 HID 接口枚举永远找不到 ✓）✓；本版改为微软官方 UMDF HID 栈（`Service=mshidumdf` + devnode `LowerFilters=WUDFRd` ✓ 本机 `hidbthle.inf` 工作栈实测 ✓），并清理误写到类键的 `LowerFilters` ✓
- 后端：`fix_device_stack()` 重写 ✓（幂等 ✓ 三步骤：devnode Service → LowerFilters → 类键清理 ✓）✓
- 制品（本地构建 ✓）：见 `dist/hermitix-twin-v0.16.21-win64-portable.zip`（由 release 流程回填 sha ✓）
- 发布记录（Release id）：**由 release 流程回填** ✓
- 验收点：设置 → 驱动管理 ✓ 等「正在自动检测并修复…」自动变成就绪文案 ✓ 或 CLI `hermitix-twin.exe vmouse probe` ✓ 应报「设备在线」✓

## 本轮制品记录（v0.16.20，2026-12-13 · 驱动管理列表式重构）
- 版本要点：R-204 ✓ 驱动卡**列表式两行** ✓（一个驱动一行 ✓ 行内自带 状态 + 一键安装/修复/卸载 ✓）✓ 组合安装入口移出驱动卡（保留在协助页横幅 ✓）✓ 说明收进悬停提示 ✓ 总判定行与 5 秒轮询线程移除 ✓
- 后端：显示器驱动新增 `install_display` / `reinstall_display` / `uninstall` op ✓（共用一条安装链 ✓ CLI 与 UI 同一实现 ✓）✓
- 制品（本地构建 ✓）：**待构建** ✓ —— 未构建**不编造 sha** ✓（构建后回填 ✓）
- 发布记录（Release id）：**未发布** ✓
- 验收点：见 `docs/交付成果/v0.16.20-真机验收操作清单.md` ✓（8 步 ✓ 每步写了应该看到什么 ✓）
