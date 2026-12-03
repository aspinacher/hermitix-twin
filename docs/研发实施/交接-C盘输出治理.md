# 交接-C盘输出治理

> 日期：2026-12-04 收尾 ｜ 用户裁决：2026-12-03「当前项目部署后不允许有任何文件输出到 C 盘，如果以前输出过也给我删除掉」；删除方式「直接删除不进入回收站」。
> 状态：代码侧 + 清理侧 + 部署侧全部完成；本文档为该治理闭环的交接记录。

## 1. 任务目标

部署与运行期零 C 盘输出；历史已输出到 C 盘的应用文件清除（永久删除，不进回收站）。三条线：**运行时数据路径总闸 → MSI 默认安装目录 → 历史残留清理**。

## 2. 完成范围

| 线 | 文件 | 机制 |
|---|---|---|
| 运行时路径 | `crates/hermitix-core/src/paths.rs` | `app_data_dir()` 解析顺序 = `HERMITIX_DATA_DIR` 环境变量 → `current_exe()` 父目录 → cwd（v0.3.2 总闸）；本次新增 `on_system_drive()`（Windows 按 `%SystemDrive%` 前缀、大小写不敏感；其他平台 false）+ 单测 `on_system_drive_flags_windows_system_prefix` |
| 启动告警 | `crates/hermitix-twin/src/main.rs` | 数据根落系统盘时 `tracing::warn!` 告警（软护栏：本地豁免运行仍可用，但明确告知违背红线 + 迁移指引） |
| MSI 目录 | `scripts/gen_installer_wxs.sh` | `<Property Id="INSTALLFOLDER" Value="${MSI_DEFAULT_DIR:-D:\Hermitix Twin}">`——WIXUI_InstallDir 浏览框走同一通道，安装对话框仍可改选；`MSI_DEFAULT_DIR` 环境变量可覆盖默认值 |
| 生成物 | `packaging/windows/hermitix.wxs` | 用最新 bundle（0.7.0）实跑生成脚本重新生成，第 11 行 Property 已生效（867 Component，UpgradeCode 未变） |
| 历史清理 | `~/.config/hermitix-twin`、`%LOCALAPPDATA%/HermitixTwin`、开始菜单快捷方式 | 详见 §3 |

## 3. 关键决策：清理三组 C 盘输出（永久删除，无备份）

用户明确「不要备份」「直接删除不进入回收站」。执行前对三类残留逐项核验性质：

| 目标 | 内容 | 性质核验 | 处置 |
|---|---|---|---|
| `~/.config/hermitix-twin/` | 旧 config（过期 schema）+ 空 trust.json（0 设备） | v0.3.2 后应用数据已改落 exe 目录且当前数据更新更全；trust 空壳系 2026-11-30 全清测试污染残留 | 删目录 |
| `%LOCALAPPDATA%/HermitixTwin/` | 旧版运行数据 | 同上，被取代的历史残留 | 删目录 |
| 开始菜单 Hermitix Twin 快捷方式 | 指向 `D:\workspace\ht-msi-test\hermitix-twin.exe` | 目录已不存在 = 悬空快捷方式（WScript.Shell COM 被安全策略拦截，改用 `strings`/`tr` 提取 lnk 内路径实证） | 删 lnk |

清理后核验：`~/.config/hermitix-twin` 与 `%LOCALAPPDATA%/HermitixTwin` 均不存在 → **ALL-CLEAR**。

## 4. 验证方式及结果

- `cargo test -p hermitix-core --lib paths::`：5 passed（含 `on_system_drive_flags_windows_system_prefix`）
- `cargo build -p hermitix-twin --bin hermitix-twin`：通过
- MSI 生成链：实跑 `scripts/gen_installer_wxs.sh` 重新生成 wxs，`INSTALLFOLDER` Property 生效
- 删除后复查：两目录均不存在，无残留

## 5. 已知限制或风险

- 软护栏（`on_system_drive` + 启动告警）只提示不阻断——本地豁免运行（产品形态）不能被误伤；硬性治理靠 MSI 默认目录与 paths 总闸。
- 已安装到 C 盘的旧实例需用户手动卸载/迁移；新装默认 D 盘，安装对话框可改选。
- MSI 每次 `wix build` 重生成 ProductCode——若后续重打 MSI，须按既定纪律同步 `releases/README/UI验收清单/product_code.txt` 四处。

## 6. 未完成事项

- 实机验收：全新 MSI 安装到默认 D 盘、运行 5 分钟后核验 C 盘零新增文件（`%LOCALAPPDATA%`、`~/.config`、`%TEMP%` 三处复查）。
- 该治理纳入 v0.7.1 发版链产物时同步更新 REVIEW。

## 7. 后续接手所需上下文

- 反硬编码纪律已遵守：D 盘默认值来自 `MSI_DEFAULT_DIR` 环境变量（可覆盖），非代码写死业务数据。
- 用户删除方式裁决（永久删、不进回收站、不备份）仅适用于其明确指令的清理场景；日常开发协作仍按 git 提交链回滚。