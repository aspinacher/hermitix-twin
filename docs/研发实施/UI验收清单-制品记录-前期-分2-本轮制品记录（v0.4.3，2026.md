# UI验收清单-制品记录-前期（分2/2 · 本轮制品记录（v0.4.3，2026）

> 按规则 22（单文档 ≤15,000 UTF-8 字节）拆出。母文件为索引。

## 本轮制品记录（v0.4.3，2026-12-01）

- 文件：`dist/hermitix-twin-v0.4.3-win64-portable.zip`（v0.4.3 设备互信机制 Phase 1 版）
- 内容：39 文件（主程序 + GTK4/VC 运行时闭包 30 DLL + schema/pixbuf），ZIP 根目录 `hermitix-twin-0.4.3-win64/`（打包时断言；zip 内文件集与 bundle staging 逐条一致，47 条目 = 39 文件 + 8 子目录）。
- ZIP 大小：16,130,041 bytes。
- SHA-256：`ac34e590663937b0c8f296cb072a32d15363f970bc3f366bd047c85113691445`。
- MSI：`dist/hermitix-twin-v0.4.3-x64.msi`（12,546,048 bytes；scripts/build_msi.sh 构建、wixpdb 生成即删；per-user、可选安装位置；未签名，RK-05 待证书；ProductCode {FDAE8A53-6472-4445-BC05-5867C89AED5D} 存证 packaging/windows/product_code.txt，UpgradeCode {1E556DBD-0F62-6654-6DAD-718C60483AB8} 未变；SHA-256 `b383a6051dae4e0fcf8d88365ac0d0265dcc30158d42c590ff79afb96ade0ddd`）。
- 状态：tag v0.4.3 与 main 已推 gitee（9bbf9dc feat / a2e1988 memory / c0816bd manifest 与发布记录 / c7dac5d 上传与匿名复核记录）；manifest latest=0.4.3；**Gitee Release 已上线（id 1389553，zip + MSI 双附件，匿名复核 sha 均与本地一致）**。
- 本版特有验证：全 workspace **208/208**（live 网络项 ignored）；新版工具链 clippy 零警告；新增环测两条——异配对码免 PIN 重连、主机撤销互信后客户端 RePair 文案；release exe 冒烟通过（见下节执行记录）。
- 未覆盖（自动测试不可替代）：D56 互信徽标/Legacy 灰显双机走查、D57 免 PIN 重连双机实测、D58 撤销文案实测、D43～D55 既有 GTK 走查、双机首帧/发现稳定性、Tier1 D3D-aware 实体 GPU、远端按键注入、CPU 路径原生 4K 实测、MSI 代码签名（RK-05 待证书）。

## 本轮制品记录（v0.4.4，2026-12-01）

- 文件：`dist/hermitix-twin-v0.4.4-win64-portable.zip`（v0.4.4 布局重设计补做 + 启动告警清理版）
- 内容：39 文件（主程序 + GTK4/VC 运行时闭包 30 DLL + schema/pixbuf），ZIP 根目录 `hermitix-twin-0.4.4-win64/`（打包时断言）。
- ZIP 大小：16,132,943 bytes。
- SHA-256：`de989609fc95dc7fe6153cfd68ca668f850219f39301c3f2c2bd88ae89f1e2cf`。
- MSI：`dist/hermitix-twin-v0.4.4-x64.msi`（12,554,240 bytes；scripts/build_msi.sh 构建、wixpdb 生成即删；per-user、可选安装位置；未签名，RK-05 待证书；ProductCode {2ABB1D35-C12B-44C8-AB73-468E7D4B1FB9} 存证 packaging/windows/product_code.txt，UpgradeCode {1E556DBD-0F62-6654-6DAD-718C60483AB8} 未变；SHA-256 `6f1e77f4605af3cfbffb51aef99f3ad049a98ef307c189124146dc8355f620fd`）。
- 状态：tag v0.4.4 与 main 已推 gitee（a0df123 版本 bump / 6de8fb9 manifest 与发布记录 / 93c20db 上传与匿名复核记录）；manifest latest=0.4.4；**Gitee Release 已上线（id 1389949，zip + MSI 双附件，匿名复核 sha 均与本地一致）**；按「只留最新版」策略 v0.4.3 Release（id 1389553）已删除（tag 保留）。
- 本版特有验证：全 workspace **208/208**（live 网络项 ignored）；新版工具链 clippy 零警告；release exe 冒烟通过（见下节执行记录）。
- 未覆盖（自动测试不可替代）：D59 布局双机真人走查（亮/暗双主题 + D40–D58 功能回归）、D56～D58 互信走查双机实测、D43～D55 既有 GTK 走查、双机首帧/发现稳定性、Tier1 D3D-aware 实体 GPU、远端按键注入、CPU 路径原生 4K 实测、MSI 代码签名（RK-05 待证书）。

## 本轮制品记录（v0.4.8，2026-12-01）

- 文件：`dist/hermitix-twin-v0.4.8-win64-portable.zip`（v0.4.8 显式色板系统与主题切换版）
- 内容：39 文件（主程序 + GTK4/VC 运行时闭包 30 DLL + schema/pixbuf），ZIP 根目录 `hermitix-twin-0.4.8-win64/`（打包时断言）。
- ZIP 大小：16,148,522 字节。
- SHA-256：`2d6c485051e3f2d196c8eea406a6916ed75f86377569ffb4948c9be280e6d0b1`。
- MSI：`dist/hermitix-twin-v0.4.8-x64.msi`（12,558,336 字节；scripts/build_msi.sh 构建、wixpdb 生成即删；per-user、可选安装位置；未签名，RK-05 待证书；ProductCode {787EAECC-CFD9-4FFC-B825-57BE461CFF15} 存证 packaging/windows/product_code.txt，UpgradeCode {1E556DBD-0F62-6654-6DAD-718C60483AB8} 未变；SHA-256 `718a42f50ab60026d22b0b9cac1efea76b652872f5de3d21062222c7a40ce6e0`，匿名下载复核一致）。
- 状态：tag v0.4.8 与 main 已推 gitee（3a53840 颜色重构源码 → release.sh 五连提交与发布记录；本提交同步五处记录）；manifest latest=0.4.8；**Gitee Release 已上线（id 1391834，zip + MSI 双附件，匿名复核 sha 均与本地一致）**；按「只留最新版」策略 v0.4.7 Release（id 1391289）已删除（tag 保留）。
- 本版特有验证：全 workspace **216/216**（ThemeChoice roundtrip 1 + theme 色板 4 新增；live 网络项 ignored）；新版工具链 clippy 零警告；release exe 冒烟通过（进程零残留、stderr 仅 2 条既知基线 Gtk measure 告警、无 CSS 解析错误=theme provider 规则全被接受）；trust.json 复扫无新增残留。
- 未覆盖（自动测试不可替代）：D65 真人走查（8 套色板亮暗外观、主题切换即时性、按钮三态与导航选中、日志四级色随主题刷新、WCAG AA 目视抽查）、D62–D64/ D56–D58/ D59/ D60/ D61 既有 GTK 走查、双机首帧/发现稳定性、Tier1 D3D-aware 实体 GPU、远端按键注入、CPU 路径原生 4K 实测、MSI 代码签名（RK-05 待证书）。

