# UI验收清单-制品记录-中期（分2/2 · 本轮制品记录（v0.7.0，2026）

> 按规则 22（单文档 ≤15,000 UTF-8 字节）拆出。母文件为索引。

## 本轮制品记录（v0.7.0，2026-12-03）

- 文件：`dist/hermitix-twin-v0.7.0-win64-portable.zip`（v0.7.0 R1 HDR 10bit 链路：P1 HDR 桌面探测与实况 / P2-B 主机 HDR 链[五条件发送门] / P2-C 客户端 HEVC Main10 回放[PQ→SDR 色调映射]）
- 内容：bundle 目录（主程序 + GTK4/VC 运行时闭包 + schema/pixbuf + Adwaita/hicolor 图标主题），ZIP 根目录 `hermitix-twin-0.7.0-win64/`（打包时断言）。
- ZIP 大小：18,804,822 字节。
- SHA-256：`3c91e4f606d1f1b1f881100c94b39a5c07ea63fff3cdcbde246d47d4fcd6ce37`。
- MSI：`dist/hermitix-twin-v0.7.0-x64.msi`（14,791,316 字节；scripts/build_msi.sh 构建；per-user、可选安装位置；未签名，RK-05 待证书；ProductCode {9D922920-6B1D-4F35-B408-6CB9D63B7A86} 存证 packaging/windows/product_code.txt（旧 {8FCD9CFF-D389-4D3D-8D17-73D89DD7C583} 降入历史），UpgradeCode 未变；SHA-256 `978f9881bdabf65d137e71077823e23005e8d20311e5951dbc1090341cf614e0`）。
- 状态：tag v0.7.0 与 main 已推 gitee（39485c3 P2-C / 0acb402 P2-B / 6ec8535 P2-A / 8420c3d P1 / f2790dc 章程消重 + bump 与发布记录）；manifest latest=0.7.0；**Gitee Release 已上线（id 1402935，zip + MSI 双附件，匿名复核 sha 均与本地一致）**；按「只留最新版」策略 v0.6.0 Release（id 1400256）已删除（tag 保留）。本版经 scripts/publish.sh 一键编排发布（全链无人工干预一次通过）。
- 本版特有验证：全 workspace **287/287**（2 ignored：live 网络项）；clippy 零警告；zip 首条目断言、双附件匿名复核 sha 均一致；GUI 冒烟通过（HERMITIX_DATA_DIR 隔离数据目录，窗口标题「Hermitix Twin」单份、图标搜索路径注册、跨 3 分 30 秒无崩溃、进程零残留——注意本沙箱为 RDP 远程会话，主机侧三个集成测试有时序波动，已 stash 对照确认非代码回归，见交接-v0.7.0发版）。
- 未覆盖（自动测试不可替代）：顶部「v0.7.0 待真人验收项」五条 + v0.6.0/v0.5.4/v0.5.3 待真人验收项沿承；多语言动态文案热切换与触摸双指/长按属 P2；MSI 安装/卸载链真机；MSI 代码签名（RK-05 待证书）。**自动更新链已知缺陷（用户 2026-12-03 报障）：备份目录多重嵌套 + 无法自动重启与更新生效——修复与更新链重设计列入 v0.7.1，见交接-更新链重设计**。

## 历史制品记录（v0.4.0，2026-11-30）

- 文件：`dist/hermitix-twin-v0.4.0-win64-portable.zip`（v0.4.0 UI 四页重构版）
- 内容：39 文件（主程序 + GTK4/VC 运行时闭包 30 DLL + schema/pixbuf），ZIP 根目录 `hermitix-twin-0.4.0-win64/`（打包时断言）。
- ZIP 大小：16,112,848 bytes。
- SHA-256：`171fbe32f06d255f4b0a8789bcd47dde7aacd4a3ad15b0504d442703d5a7846f`。
- MSI：`dist/hermitix-twin-v0.4.0-x64.msi`（12,554,240 bytes；scripts/build_msi.sh 复建、wixpdb 生成即删；per-user、可选安装位置；未签名，RK-05 待证书；ProductCode {2D6DB3EF-9714-405D-A6C5-BD8158B72CFC} 存证 packaging/windows/product_code.txt，UpgradeCode {1E556DBD-0F62-6654-6DAD-718C60483AB8} 未变；SHA-256 `149d173f37ef8941ccaa0e451e87a9af0854b09a946142bf710286055d3d8f32`）。
- 状态：tag v0.4.0 与 main 已推 gitee（ddc3795）；manifest latest=0.4.0；Gitee Release 附件上传待 GITEE_TOKEN（发布说明 dist/releases/v0.4.0.md）。
- 本版特有验证：全 workspace **189/189**（端口钩子下集成测试真实运行）；`cargo build --all-targets` 零警告；release exe 启动冒烟通过（主窗口标题正常）。
- 未覆盖（自动测试不可替代）：D43～D50 四页交互 GTK 真人走查、双机首帧/发现稳定性、Tier1 D3D-aware 实体 GPU、远端按键注入、v0.3.5–v0.3.7 与 v0.4.0 的 Gitee Release 创建与附件上传、git 历史 spinach 旧署名重写（用户暂不重写）。

## 本轮制品记录（v0.6.0，2026-12-03）

- 文件：`dist/hermitix-twin-v0.6.0-win64-portable.zip`（v0.6.0 特性矩阵第一期：R5 屏幕常亮 / R4 编解码选择 / R6 P1 显示模式 / R3 P1 触摸屏 / R2 P1 多语言 + 协议 v2）
- 内容：bundle 目录（主程序 + GTK4/VC 运行时闭包 + schema/pixbuf + Adwaita/hicolor 图标主题），ZIP 根目录 `hermitix-twin-0.6.0-win64/`（打包时断言）。
- ZIP 大小：18,782,887 字节。
- SHA-256：`87780eab8a926c0449de544b65448391f1a117dc4b72df54a382073e226c06e9`。
- MSI：`dist/hermitix-twin-v0.6.0-x64.msi`（14,774,932 字节；scripts/build_msi.sh 构建；per-user、可选安装位置；未签名，RK-05 待证书；ProductCode {8FCD9CFF-D389-4D3D-8D17-73D89DD7C583} 存证 packaging/windows/product_code.txt（旧 {D319C999-DD10-41EF-9AEC-C6ABE2281E1B} 降入历史），UpgradeCode 未变；SHA-256 `cbd6bf470b03e05c00769ae3345cf1215060b41dd04b410fc5f4cff4a5a59159`）。
- 状态：tag v0.6.0 与 main 已推 gitee（4f798e5 协议 v2 / 18cb67f R5 / 2879757 R4 / 08adde9 R6 P1 / 9003fdc R3 P1 / 7d7a02f R2 P1 / 0254bd3 发版记录）；manifest latest=0.6.0；**Gitee Release 已上线（id 1400256，zip + MSI 双附件，匿名复核 sha 均与本地一致）**；按「只留最新版」策略 v0.5.4 Release（id 1398423）已删除（tag 保留）。本版经 scripts/publish.sh 一键编排发布（第二次端到端实跑，一次通过）。
- 本版特有验证：全 workspace **263/263**（2 ignored：live 网络项）；clippy 零警告；zip 首条目断言、双附件匿名复核 sha 均一致；GUI 冒烟通过（HERMITIX_DATA_DIR 隔离数据目录，窗口标题「Hermitix Twin」单份、图标搜索路径注册、跨 35s 无崩溃、进程零残留）。
- 未覆盖（自动测试不可替代）：顶部「v0.6.0 待真人验收项」五条 + v0.5.4/v0.5.3 待真人验收项沿承；多语言动态文案热切换与触摸双指/长按属 P2；MSI 安装/卸载链真机；MSI 代码签名（RK-05 待证书）。

## 本轮制品记录（v0.5.4，2026-12-02）

- 文件：`dist/hermitix-twin-v0.5.4-win64-portable.zip`（v0.5.4 四项报障修复 + 统计行显隐 + bundle 图标主题落位版）
- 内容：860 文件（主程序 + GTK4/VC 运行时闭包 30 DLL + schema/pixbuf + **Adwaita/hicolor 图标主题**），ZIP 根目录 `hermitix-twin-0.5.4-win64/`（打包时断言）。
- ZIP 大小：18,725,745 字节。
- SHA-256：`027746b83c8d0e2cd211979d1b182750888010d82b33f0273e8287a8025d8d9d`。
- MSI：`dist/hermitix-twin-v0.5.4-x64.msi`（14,742,164 字节；scripts/build_msi.sh 构建、wixpdb 生成即删；per-user、可选安装位置；未签名，RK-05 待证书；ProductCode {D319C999-DD10-41EF-9AEC-C6ABE2281E1B} 存证 packaging/windows/product_code.txt，UpgradeCode {1E556DBD-0F62-6654-6DAD-718C60483AB8} 未变；SHA-256 `3945be829133caf6a3a51f79d5b9e5986a6d65a4ed250325e8f089a575471b7c`）。
- 状态：tag v0.5.4 与 main 已推 gitee（612a1ef 四项修复 / c328180 按键映射方案 / aae913e show_stats + v0.6 方案 / 5ee744a bundle 脚本缺 fi 修复 / 19b2066 bump 0.5.4 / c484094 manifest 与发布记录 / 本轮记录同步提交）；manifest latest=0.5.4；**Gitee Release 已上线（id 1398423，zip + MSI 双附件，匿名复核 sha 均与本地一致）**；按「只留最新版」策略 v0.5.3 Release（id 1396750）已删除（tag 保留）。**本版经 scripts/publish.sh 一键编排发布（首次端到端实跑）**，途中修复两处脚本缺陷（bundle 脚本 if 缺 fi / publish.sh bump 未同步 Cargo.lock）。
- 本版特有验证：全 workspace **80/80**（2 ignored：live 网络项）；clippy 零警告；zip 首条目断言、Adwaita index.theme 产物自检、双附件匿名复核 sha 均一致；GUI 冒烟通过（HERMITIX_DATA_DIR 隔离数据目录，窗口标题「Hermitix Twin」单份、图标搜索路径注册日志、Host 广播正常、跨 35s 无崩溃、进程零残留）。
- 未覆盖（自动测试不可替代）：双机真人走查见顶部「v0.5.4 待真人验收项」与 v0.5.3 待真人验收项；MSI 安装/卸载链真机；MSI 代码签名（RK-05 待证书）。

