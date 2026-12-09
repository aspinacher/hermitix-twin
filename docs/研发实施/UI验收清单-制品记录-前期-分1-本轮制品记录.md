# UI验收清单-制品记录-前期（分1/2 · 本轮制品记录）

> 按规则 22（单文档 ≤15,000 UTF-8 字节）拆出。母文件为索引。

# UI 验收清单 · 制品与批次记录（制品记录-前期）

> 自 `UI验收清单-制品记录存档.md` 拆出（规则 22）。

## 本轮制品记录

- 文件：`dist/hermitix-twin-v0.3.5-win64-portable.zip`（v0.3.5）
- 内容：39 文件（主程序 + GTK4/VC 运行时闭包 30 DLL + schema/pixbuf），ZIP 根目录 `hermitix-twin-0.3.5-win64/`。
- 大小：16,032,378 bytes；ZIP 完整性 unzip -l 通过（47 条目，首条目 `hermitix-twin-0.3.5-win64/`）。
- SHA-256：`54cf4cc2f69e94b1fc2f928a9269e66542605b67cef512c80afe6eccfe93f72d`。
- MSI：`dist/hermitix-twin-v0.3.5-x64.msi`（12,451,840 bytes；SHA-256 `449d00c4765c98292344dcdef170ae1f3348aad0ad4652dcdeded2ea43a01a80`；per-user、可选安装位置；未签名，RK-05 待证书；UpgradeCode {1E556DBD-0F62-6654-6DAD-718C60483AB8} 未变；wxs 由 gen_installer_wxs.sh 按 0.3.5 bundle 生成，版本 0.3.5.0）。
- 状态：tag v0.3.5 与 main 已推 gitee（7aacc74 代码 / 137352f lock / aa657a3 manifest 与发布记录 / 3dc67ab 制品记录）；Gitee Release 附件上传待 GITEE_TOKEN（脚本 exit 42 前已完成 zip/manifest(latest=0.3.5)/main/tag 推送；MSI 为发布后手工构建补齐，待下次 release 记录一并上传）。
- 本版特有验证：全 workspace 164/164（161 + M4-A 协议层 3 单测）；GTK/双机层待真人按 D33/D34/D35 走查（沉浸模式为新增 GTK 交互，自动测试不覆盖）。
- **重建留档（清理期异常）**：2026-11-29 存储清理执行期间，dist/ 内**未跟踪**的本版 zip/MSI 被异常删除（git 跟踪的 manifest/releases 已 `git checkout` 完整恢复）。本节 zip/MSI 为按同一 `target/release/hermitix-twin.exe`（18:06 构建，未被清理触及）重建：zip 内 exe 与 release exe **逐字节一致**（sha `39a77a07ce517fde778f3a76f9f8ab85fe76a13b218392a857bcec4279294913`），39 文件闭包同构；因 zip 内嵌文件 mtime 方差不可复现，整包 sha 与原记录（zip `9c6f97f9…` / MSI `d32828de…`，见 git 提交 3dc67ab 之前的制品记录）不同，以本节为准。异常根因分析见《旧制品与过时文件清理方案.md》§11 执行记录。

- 文件：`dist/hermitix-twin-v0.3.4-win64-portable.zip`（v0.3.4）
- 内容：39 文件（主程序 + GTK4/VC 运行时闭包 30 DLL + schema/pixbuf），ZIP 根目录 `hermitix-twin-0.3.4-win64/`。
- 大小：16,024,186 bytes；ZIP 完整性 tar.exe -t 通过（47 条目，首条目 `hermitix-twin-0.3.4-win64/`）。
- SHA-256：`76204ee572cff677ba34c803cecdb9b523ce55b4a965ff8a3efc2920c3e02342`。
- MSI：`dist/hermitix-twin-0.3.4-x64.msi`（12,468,224 bytes；SHA-256 `5226450ea1d44f36818ebde69bfbcc3f1600aa9cbc917a81e4a0e5f2038e9511`；per-user、可选安装位置；未签名，RK-05 待证书；UpgradeCode {1E556DBD-0F62-6654-6DAD-718C60483AB8} 未变）。
- 状态：本地已生成；tag v0.3.4 与 main 已推 gitee（35b70df）；Gitee Release 附件上传待 GITEE_TOKEN（脚本 exit 42 前已完成 manifest/manifest latest=0.3.4/main/tag 推送）。
- 本版特有验证：全 workspace 158/158（hermitix-capture 新增 3 个源矩形防回归单测）；本机实证 Tier2（VP 真实通路）端到端正确性**首验**：修复前 pure_probe `src:kkkkkkkk / t2:UUUUUUUU`（常量均值 216.5）→ 修复后 `src:kkkkkkkk / t2:Ukkkkkkkk`；「Tier1 D3D-aware 实体 GPU 验证」历史挂起项仍未解除（本次验证的是 Tier2/VP 通路）。

- 文件：`dist/hermitix-twin-v0.3.3-win64-portable.zip`（v0.3.3）
- 内容：39 文件（主程序 + GTK4/VC 运行时闭包 30 DLL + schema/pixbuf），ZIP 根目录 `hermitix-twin-0.3.3-win64/`。
- 大小：16,021,633 bytes；ZIP 完整性 tar.exe -t 通过（首条目 `hermitix-twin-0.3.3-win64/`；本机 PATH 无 zip 命令，与 release.sh 回退分支一致）。
- SHA-256：`61ee9095e1510791dfce99c8a758e79e6c6a839a83794c7b90459152b46c19b5`。
- MSI：`dist/hermitix-twin-v0.3.3-x64.msi`（12,455,936 bytes；SHA-256 `a228dbdf6c24bff035583f2be7d1dd50d8fecab9ff2755bef3a77f09bd140070`；per-user、可选安装位置；未签名，RK-05 待证书；UpgradeCode {1E556DBD-0F62-6654-6DAD-718C60483AB8} 未变）。
- 状态：本地已生成；tag v0.3.3 与 main 已推 gitee（1e1c616）；Gitee Release 附件上传待 GITEE_TOKEN（脚本 exit 42 前已完成 manifest/manifest latest=0.3.3/main/tag 推送）。
- 本版特有验证：全 workspace 155/155（新增 4 个适配器裁决 + 3 个试采/改选策略单测）；本机实证：非远控时段仅两块物理 NVIDIA 4060 Ti（#0 主屏输出真实桌面、12 帧试采仅首帧纯色），IDD 适配器仅向日葵远控会话建立时动态出现。

- 文件：`dist/hermitix-twin-v0.3.2-win64-portable.zip`（v0.3.2）
- 内容：39 文件（主程序 + GTK4/VC 运行时闭包 30 DLL + schema/pixbuf），ZIP 根目录 `hermitix-twin-0.3.2-win64/`。
- 大小：16,014,071 bytes；ZIP 完整性 unzip -t 通过（首条目 `hermitix-twin-0.3.2-win64/`）。
- SHA-256：`930d901e9e2b4fe4ecf93e5066c952d8d5a6159e5288e7225ea8dcdd07f255c6`。
- MSI：`dist/hermitix-twin-v0.3.2-x64.msi`（12,443,648 bytes；SHA-256 `12d26694c76ac012619cb1467d5c5a9c4f4f2e3f588a389107d8ae20e1f868a9`；per-user、可选安装位置；未签名，RK-05 待证书）。
- 状态：本地已生成；Gitee Release 附件上传待 GITEE_TOKEN（脚本 exit 42 前已完成 manifest/tag/main 推送）。
- 本版特有验证：全 workspace 149/149（新增 6 个 `gpu_adapter_plan` 裁决单测）；现场实证：本机 DXGI 枚举含 IDD 虚拟显示适配器（向日葵/AweSun），v0.3.2 起会标注并不再被选为桌面复制源。

- 文件：`dist/hermitix-twin-v0.3.1-win64-portable.zip`（v0.3.1）
- 内容：39 文件（主程序 + GTK4/VC 运行时闭包 30 DLL + schema/pixbuf），ZIP 根目录 `hermitix-twin-0.3.1-win64/`。
- 大小：16,001,696 bytes；ZIP 完整性 unzip -t 通过（首条目 `hermitix-twin-0.3.1-win64/`）。
- SHA-256：`b2e8fcb0a0140f24290b3634ea2ed3478e32b5f70dfcd129c018781cd8222074`。
- MSI：`dist/hermitix-twin-v0.3.1-x64.msi`（12,443,648 bytes；SHA-256 `3edc05069f099448bd969e1d52a396a187e743cd8637a309edee74bcdb0449b2`；per-user、可选安装位置；未签名，RK-05 待证书）。
- 状态：本地已生成；Gitee Release 附件上传待 GITEE_TOKEN（脚本 exit 42 前已完成 manifest/tag/main 推送）。
- 本版特有验证：RDP 现场实测 DXGI DuplicateOutput 初始化失败（0x8000FFFF）证明远程会话不可用；content_probe 探针留存（crates/hermitix-capture/examples/content_probe.rs）；全 workspace 139/139。

- 文件：`dist/hermitix-twin-v0.2.8-win64-portable.zip`（v0.2.8）
- 内容：47 个条目（39 文件 + 目录），包含主程序、GTK4/VC 运行时（闭包 34 个 DLL）、schema 与 pixbuf 加载器；ZIP 根目录仅 `hermitix-twin-0.2.8-win64/`。
- 自动验证：全 workspace 130/130；真实 Runtime 闭环验证无效 GPU 回退 CPU、主机预览/客户端非全黑首帧、原客户端不断线收到热更新 640×360、**观看中断线自动重连**；真实 MF 回环通过。ZIP 首条目与大小经 unzip 核验。
- ZIP 大小：15,950,959 bytes。
- SHA-256：`ddbf391a29f36ada577584695fb43b3129d551e3cf2dbd608aa4da4395c1c925`。
- MSI：`dist/hermitix-twin-v0.2.8-x64.msi`（12,390,400 bytes；Manufacturer `aspinacher (一颗菠菜)`；Package Codepage 65001 UTF-8；UpgradeCode 未变）。**未签名**（SmartScreen 提示属预期，RK-05 待证书）。v0.2.8 Release 已上线（Gitee id 1381981，zip+MSI 双附件，匿名复核 sha 一致，manifest 前推 latest=0.2.8）。注：该 Release 已于 2026-11-30 按用户裁决「只保留最新版制品」移除，tag v0.2.8 保留。
- 未覆盖：两台 Windows 跨机首帧/发现稳定性、B3/B4/B9、C3/C9/C10、D 区新版（D6 显示器下拉/D14～D16 日志面板）、B7/B8/C8/D5 真人验收、Tier1 D3D-aware 实体 GPU、远端按键注入。自动测试不能替代这些硬件/GTK 验收。

## 本轮制品记录（v0.3.7，2026-11-29）

- 文件：`dist/hermitix-twin-v0.3.7-win64-portable.zip`（v0.3.7 向日葵式首屏版）
- 内容：39 文件（主程序 + GTK4/VC 运行时闭包 30 DLL + schema/pixbuf），ZIP 根目录 `hermitix-twin-0.3.7-win64/`（打包时断言）。
- ZIP 大小：16,086,701 bytes。
- SHA-256：`0182cbca2cf304b19761120e6823954a535b2dde584b15014a20e404c05c04f5`。
- MSI：`dist/hermitix-twin-v0.3.7-x64.msi`（12,533,760 bytes；per-user、可选安装位置；未签名，RK-05 待证书；ProductCode {0FAD1EAE-41DF-4579-B1DF-AF2D8F7A7548} 存证 packaging/windows/product_code.txt，UpgradeCode {1E556DBD-0F62-6654-6DAD-718C60483AB8} 未变；SHA-256 `96acc8adc7e2bb2b8d0b298dc64168aa7ae17df911698db1cbb7fbf400937a3d`）。
- 状态：tag v0.3.7 与 main 已推 gitee（e785d5e）；manifest latest=0.3.7；Gitee Release 附件上传待 GITEE_TOKEN（发布说明 dist/releases/v0.3.7.md）。
- 本版特有验证：全 workspace **180/180**（live 网络项 ignored）；`cargo build --all-targets` 零警告；release exe 启动冒烟通过（主窗口标题 Hermitix Twin）。
- 未覆盖（自动测试不可替代）：D39～D42 向日葵式首屏 GTK 真人走查、双机首帧/发现稳定性、Tier1 D3D-aware 实体 GPU、远端按键注入、git 历史 spinach 旧署名重写（用户暂不重写）。

## 本轮制品记录（v0.4.1，2026-11-30）

- 文件：`dist/hermitix-twin-v0.4.1-win64-portable.zip`（v0.4.1 清晰度/卡顿修复版）
- 内容：39 文件（主程序 + GTK4/VC 运行时闭包 30 DLL + schema/pixbuf），ZIP 根目录 `hermitix-twin-0.4.1-win64/`（打包时断言）。
- ZIP 大小：16,113,531 bytes。
- SHA-256：`5d0e5cb796ad88ac6b49c054de18469c7b5abb4596a93ad350eb3f9a1dadd4d1`。
- MSI：`dist/hermitix-twin-v0.4.1-x64.msi`（12,521,472 bytes；scripts/build_msi.sh 构建、wixpdb 生成即删；per-user、可选安装位置；未签名，RK-05 待证书；ProductCode {78EEB2F9-67AB-482E-AADC-C9DE70237D84} 存证 packaging/windows/product_code.txt，UpgradeCode {1E556DBD-0F62-6654-6DAD-718C60483AB8} 未变；SHA-256 `3e7d6e21e96133785090d56d62395cf39f49098f7d1a3c4f924b2ecedf61d622`）。
- 状态：tag v0.4.1 与 main 已推 gitee（9ad2cf8）；manifest latest=0.4.1；Gitee Release 附件上传待 GITEE_TOKEN（发布说明 dist/releases/v0.4.1.md）。
- 本版特有验证：全 workspace **190/190**；`cargo build --all-targets` 零警告；release exe 启动冒烟通过（仅已知瞬态 Gtk measure 提示）。
- 未覆盖（自动测试不可替代）：D51 清晰度/卡顿双机实测、D43～D50 四页交互 GTK 真人走查、双机首帧/发现稳定性、Tier1 D3D-aware 实体 GPU、远端按键注入、CPU 路径原生 4K 实测、v0.3.5–v0.4.1 各版 Gitee Release 创建与附件上传、git 历史 spinach 旧署名重写（用户暂不重写）。

## 本轮制品记录（v0.4.2，2026-11-30）

- 文件：`dist/hermitix-twin-v0.4.2-win64-portable.zip`（v0.4.2 GOP 优化 + 设备删除 + 视觉重设计版）
- 内容：39 文件（主程序 + GTK4/VC 运行时闭包 30 DLL + schema/pixbuf），ZIP 根目录 `hermitix-twin-0.4.2-win64/`（打包时断言）。
- ZIP 大小：16,118,649 bytes。
- SHA-256：`a40552bc05238897b0ad8c796f76bce8afd8a5a7d7900a81fd3018942b4deb93`。
- MSI：`dist/hermitix-twin-v0.4.2-x64.msi`（12,533,760 bytes；scripts/build_msi.sh 构建、wixpdb 生成即删；per-user、可选安装位置；未签名，RK-05 待证书；ProductCode {70E4BE4A-AC31-4528-BC8D-582385FDE288} 存证 packaging/windows/product_code.txt，UpgradeCode {1E556DBD-0F62-6654-6DAD-718C60483AB8} 未变；SHA-256 `6ce7d43d250aa1c7632381e0d9dceaae54d2bb623aef2db67535ff400293866c`）。
- 状态：tag v0.4.2 与 main 已推 gitee（f47ca9e 版本 bump / 7522fb2 manifest 与发布记录 / 8df8c6b release.sh 尾步 add -f 修正 / cb5f9fc 上传与匿名复核记录）；manifest latest=0.4.2；**Gitee Release 已上线（id 1388424，zip + MSI 双附件，匿名复核 sha 均与本地一致）**。
- 本版特有验证：全 workspace **193/193**（live 网络项 ignored）；新版工具链 clippy 零警告；release exe 冒烟通过（主窗口标题 Hermitix Twin、响应正常、进程零残留）。
- 顺带修复：release.sh 收尾 `git add` 漏 `-f`（dist 被 gitignore）——带 GITEE_TOKEN 走全流程时最后一步必失败（v0.4.2 实测复现并已修，见 8df8c6b）。
- 未覆盖（自动测试不可替代）：D52 GOP 双机实测（码率收益/丢包劣化时长）、D54 设备删除交互、D55 视觉重设计亮/暗双主题走查、D43～D51 既有 GTK 走查、双机首帧/发现稳定性、Tier1 D3D-aware 实体 GPU、远端按键注入、CPU 路径原生 4K 实测。

