# 构建发布（分2/2 · 10 Windows 安装包实测记录）

> 按规则 22（单文档 ≤15,000 UTF-8 字节）拆出。母文件为索引。

## 10 Windows 安装包实测记录（2026-11-27）

> 依据 §1.2 产物清单先行交付 Windows 侧安装器（PC 端研发完成标志）；实测环境 Windows 11 x64、WiX v7.0.1（`dotnet tool`）。

### 10.1 产物

| 产物 | 路径 | 大小 | SHA-256（节选） |
| --- | --- | --- | --- |
| MSI 安装器（可选安装位置） | `dist/hermitix-twin-v0.2.8-x64.msi` | 12.4 MB | `4e2c…`（v0.2.8，见 git tag v0.2.8 提交记录） |
| 便携 zip（免安装，推荐分发） | `dist/hermitix-twin-v0.2.8-win64-portable.zip` | 15,950,959 bytes | `ddbf391a29f36ada…`（v0.2.8） |
| 便携目录（免安装） | `dist/hermitix-twin-0.2.8-win64/` | 41 MB / 39 文件 | — |
| MSI 安装器（历史，v0.2.2） | `dist/hermitix-twin-0.1.0-x64.msi` | 11 MB | `cc0a603fc488bfd9…`（历史 SHA 见 git log） |

> v0.2.8 注意事项：① MSI 的 `Manufacturer` 含中文，Package 需 `Codepage="65001"`（UTF-8），
> 否则 WiX 报 WIX0311 并丢字符串；② release.sh 三处健壮性修复：函数定义前移（避免
> command not found）、`git add -f`（dist 有忽略规则，manifest/发布记录是有意跟踪）、
> zip_first_entry 用 sed 消费输入（pipefail 下 head -1 的 SIGPIPE 141 竞态）、
> manifest 相等版本且 tag 未建时允许断点续跑。细节见 git log。

### 10.2 构建方法（三步，可复现）

```bash
# 1) 便携目录：exe + DLL 闭包（gtk_bundle_closure.sh 按 import 表传递闭包）
#    + share/glib-2.0/schemas + pixbuf 缓存
./scripts/make_windows_bundle.sh          # → dist/hermitix-twin-0.1.0-win64/

# 2+3) MSI 一键构建（v2.0 固化，2026-11-30）：gen_installer_wxs.sh + wix build
#    + sha256 + wixpdb 生成即删 + 存证提示；HT_CLEAN_STAGING=1 可构建后删 bundle staging。
#    等价于原来的手工第 2、3 步（-ext WixToolset.UI.wixext 防 WIX0200）。
./scripts/build_msi.sh
```

### 10.3 安装器特性

- **安装位置可选**：`WixUI_InstallDir` + `INSTALLFOLDER` 属性，安装向导含目录选择页，用户可改到任意路径（实测装到 `D:\hermitix-final-test` 成功）。
- **作用域 per-user**（`Package Scope="perUser"`）：默认装 `%LOCALAPPDATA%\Programs\Hermitix Twin\`，无需管理员权限，普通用户即可安装/卸载。
- 开始菜单 + 桌面快捷方式；卸载入口注册在「设置 → 应用」（ARP）。
- 随附 Apache-2.0 LICENSE.txt 与 README.txt（便携说明）。

### 10.4 验证证据（2026-11-27，日志已提炼存档）

| 验证项 | 结果 | 证据（MSI 日志关键行） |
| --- | --- | --- |
| 自定义目录安装 | ✅ | `INSTALLFOLDER = D:\hermitix-final-test\`；`Dir (target): Key: INSTALLFOLDER, Object: D:\hermitix-final-test\` |
| 安装完成 | ✅ | `Product: Hermitix Twin -- Installation completed successfully.`；`MainEngineThread is returning 0` |
| 开始菜单快捷方式 | ✅ | `ShortcutCreate(Name=…Hermitix Twin,,,FileName=D:\hermitix-final-test\hermitix-twin.exe,…)` |
| 桌面快捷方式 | ✅ | Desktop 目录 ShortcutCreate 同左 |
| ARP 卸载注册 | ✅ | 安装后 `HKCU\…\Uninstall` 有 DisplayName=Hermitix Twin；卸载后该项消失 |
| 安装后 exe 运行 | ✅ | 安装后直接运行 exe，DLL 自包含（39 文件闭包），外部 cwd 启动正常 |
| 卸载 | ✅ | `msiexec /x {44B31277-39DE-4BCF-99DB-42379E0CAA80}`：ARP 项与安装目录一并移除，无残留 |

### 10.5 已知限制与债项

1. **未签名**：§6.1 代码签名证书未落地，当前 MSI 无 Authenticode 签名，SmartScreen 会提示；正式发布前必须签名（RK-05）。
2. **清理纪律**：发布/构建缓存（`target/`、`dist/` 旧制品）的清理规则与执行记录见《旧制品与过时文件清理方案.md》；磁盘可用 <30 GB 时应先按该方案阶段 1（零风险项）复清再做构建。
2. **Linux/macOS 等平台安装器未做**：按用户指示 PC 端优先，其他平台按 §1.2 清单随 M3/M4 推进。
3. 卸载数据策略：当前卸载只删安装目录，用户数据（信任库、配置）位于 `%APPDATA%`，不在卸载范围——符合 §8.4「数据目录向下兼容读取」语义，正式版改为显式询问。

## 11 一键发布（U4：发布流程固化，2026-11-29）

自动更新的「发布侧」由此落地为一条命令：`scripts/release.sh`（Git Bash 执行）。

### 11.1 流程（与《自动更新机制详细设计》U4 一致）

```
版本校验（三段式 / tag 未用 / manifest.latest 必须递增）
  → 测试门禁 cargo test --workspace --all-targets（SKIP_TESTS=1 可跳）
  → make_windows_bundle.sh（release + GTK 闭包 bundle）
  → 打包 zip（断言内部根目录 = hermitix-twin-{版本}-win64/）
  → sha256 + 字节数 → 生成 dist/manifest.json
  → git 提交/tag/推送 → Gitee Release + 附件上传（需 GITEE_TOKEN）
  → 匿名复核：不带任何凭据下载附件，sha256 与本地一致才收尾
```

### 11.2 安全边界（脚本硬约束）

| 项 | 规则 |
| --- | --- |
| 凭据 | 只从环境变量 `GITEE_TOKEN` 读取；脚本、日志、提交记录均不落令牌 |
| 无 token | 本地产物（bundle/zip/manifest/发布记录）照常生成，打印手工上传步骤后以 42 退出——不碰远端 |
| 远端写 | 仅两件：git 推送（tag + main）与创建/上传 Release |
| 版本号 | 只进不退：Cargo.toml 升号是发布的唯一入口；tag 已存在、manifest.latest 不低于新版本都会中断 |
| 制品一致性 | zip 根目录断言 + 发布后匿名下载 sha256 比对，任一不符即失败 |

### 11.3 用法

```bash
scripts/release.sh                        # 本地全流程；有 GITEE_TOKEN 才发布
GITEE_TOKEN=<私人令牌> scripts/release.sh # 完整发布（令牌需含 releases 权限）
NOTES_FILE=docs/release-notes-v0.3.0.md scripts/release.sh  # 自定义发布说明
SKIP_TESTS=1 scripts/release.sh           # 跳过测试门禁（不建议）
RELEASE_REMOTE=gitee scripts/release.sh   # 指定推送 remote（默认自动探测 origin/gitee/aspinacher）
```

令牌获取：gitee.com → 设置 → 私人令牌（权限勾选 `projects/releases`）。不要把令牌写进任何文件。

### 11.4 zip 格式修正（重要）

历史 v0.2.7 发布包是用 PowerShell 5.1 的 `Compress-Archive` 生成的，条目为反斜杠分隔（形如 `hermitix-twin-0.1.0-win64\cairo-2.dll`）——非标准 zip，Linux/WSL 侧 `unzip`、`zipdetails` 等工具不识别条目名。本脚本统一改走标准 zip 工具链（`zip` 或 Windows 自带 `tar.exe -a -c -f x.zip`，均为正斜杠 + deflate）。

消费侧（更新器）已验证两类分隔符都能解压：`updater::tests::extract_real_published_zip_with_backslash_entries` 直接对 dist 下真实发布包做「解压 + 单层根目录提升」冒烟（仅本机有制品时运行）。发布包根目录错位（`hermitix-twin-0.1.0-win64/`）由 `flatten_single_root` 在解压后自动提升，本脚本再从源头断言根目录名，形成双保险。

### 11.5 待办

1. 首次正式发布（v0.3.0）需用户提供 GITEE_TOKEN，或按 11.3 走无 token 分支手工上传。
2. GPG 签名 tag（§9.2）与 Authenticode 签名（§6.1）未纳入本脚本，待证书落地。

