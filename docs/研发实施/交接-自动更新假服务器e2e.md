# 交接文档：自动更新假服务器全链路 e2e

日期：2026-12-02 ｜ 关联版本：v0.5.1 之后的测试补强（无版本号变更）｜ 状态：已完成

## 1. 任务目标

补齐 v0.5.0「自动更新全功能」遗留的验收缺口：**用假 manifest 服务器把更新全链路（拉清单→比版本→预检→下载→SHA-256 校验→解压暂存）用受控数据闭环验证**。此前该链路只有 `live_fetch_manifest_from_gitee`（`#[ignore]` 手动跑、依赖真实 Gitee 可用性、只覆盖 fetch 一步），下载/校验/解压从未在受控环境端到端跑过。

## 2. 完成范围

- `crates/hermitix-twin/src/updater.rs` 测试模块新增 3 项（均随发布测试门禁自动执行）：
  - `FakeOrigin`：127.0.0.1 ephemeral 端口零依赖迷你 HTTP 源（std::net 手写，serve `/manifest.json` 与 `/asset`，其余 404，响应带 `Connection: close`）；Drop 时置停止位 + 唤醒 accept，服务线程确定退出。
  - `build_fake_release_zip`：用 zip 2.6.1 `SimpleFileOptions`(Deflated) 自制与真实发布包同构的 zip（单层版本根目录 + exe + share/ 子目录）。
  - `e2e_fake_origin_full_update_chain`：全链路断言（详见 §4）。
- `.workbuddy/memory/MEMORY.md` 超限蒸馏重写（17314B → ~2900 字符）；当日日志追加本条记录。
- 本交接文档。

**未改动任何生产代码路径**（`#[cfg(test)]` 之外零 diff），出厂二进制与 v0.5.1 逐字节一致。

## 3. 关键改动与决策

- **本地回环而非 mock**：选择真实 TcpListener + 真实 ureq 传输，覆盖 HTTP 状态码映射（404→含发布页出口的中文原因）在真实链路上的行为，而非只测纯函数。
- **ephemeral 端口（:0）**：避开固定端口冲突；测试门禁本就 `--test-threads=1` 串行，无并行绑定竞态。
- **不调用 `download_and_verify`/`apply_update`**：二者写 `app_data_dir()`（真实数据路径），违反单测落盘纪律；e2e 按其内部步骤等价直驱 `probe_asset` / `download_asset` / `verify_asset` / `extract_zip`，落盘点全部在 `target/updater-test`。
- **`Connection: close`**：ureq 不保留连接，每请求一连接，服务端路由与 Drop 唤醒逻辑保持简单确定。
- **`move` 闭包现场生成清单**：端口绑定后才知道 URL，清单体由 `FnOnce(&str)` 闭包在服务线程内生成；预克隆 `asset_name`/`sha` 供断言复用。
- **不发版裁决**：纯测试变更、出厂二进制零变化，判定不触发 v0.5.2（避免同二进制重复发版）；按「发版零确认」条款的立法本意（用户可见状态变化即发），此处无可发布增量。

## 4. 验证方式及结果

- `cargo test -p hermitix-twin updater::tests::e2e_fake_origin -- --nocapture`：1 passed（0.01s）。
- 发布测试门禁原样重跑：`cargo test --workspace --all-targets -- --test-threads=1` → **224 passed; 2 ignored; 0 failed**（较 v0.5.1 的 223 +1）。
- `cargo clippy --workspace --all-targets`：0 警告。
- e2e 覆盖的断言点：清单 fetch/parse；`has_newer_than` 语义（9.9.9 新于当前、同版本不算新）；`win64_asset` 命中与 size 一致；预检 Ok；缺失资产 404 → 文案含状态码 + 发布页链接；下载内容与源逐字节一致；进度回调单调不减且完成时已下载=总量；正确 SHA-256 通过、篡改哈希被拒（"SHA-256 校验失败"）；解压后 exe/share 提升到暂存根、旧版本目录不残留。

## 5. 已知限制或风险

- 回环绑定在极端沙箱（禁 localhost bind）会失败——本机与 CI 环境均正常；若遇禁 bind 环境，退化方案是给该测试加 `#[ignore]`（与 `live_fetch` 并列手动跑）。
- `flatten_single_root` 内部走 `log_event` 会往 `target/debug/logs/updater.log` 追加一行（build 输出目录、gitignore，非用户数据；v0.5.0 既有测试同样如此，未扩大污染面）。
- 迷你服务器只实现 GET 请求行解析，不做 keep-alive/分块编码——对 ureq 单次 GET 足够，不面向其他客户端。

## 6. 未完成事项

- 自动更新的**应用替换段（U3 helper bat 实测）**：v0.5.0 已在隔离目录手工驱动过一次（CRLF 修复取证），尚无自动化回归；后续可把 `materialize_update_bat_for_manual_e2e` 升级为真实驱动 bat 的集成测试（需隔离安装目录 + 假 exe 进程，注意 tasklist 等待 90s 上限）。
- D72–D78 等真人走查、无边框边缘缩放实机确认（需用户实机，见 MEMORY.md 待办区）。

## 7. 后续接手所需上下文

- 入口：`crates/hermitix-twin/src/updater.rs` 测试模块尾部「假服务器 e2e」节（约 1271 行起）。
- 设计文档：`docs/研发实施/自动更新方案.md`（v0.5.0 全功能设计）。
- 相关纪律：单测落盘纪律（测试禁写真实数据路径，落 `target/updater-test` 或 `HERMITIX_DATA_DIR` 隔离子目录）；反硬编码纪律（本测试所有数据现场生成，无写死配置）。
- 遗留的 `#[ignore]` 手动项：`updater::tests::live_fetch_manifest_from_gitee`、`materialize_update_bat_for_manual_e2e`、`extract_real_published_zip_with_backslash_entries`。