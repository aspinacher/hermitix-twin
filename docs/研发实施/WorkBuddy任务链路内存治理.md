# WorkBuddy 任务链路内存增长排查与治理（v1.0，2026-11-29）

> 口径：**已排除「大模型本身」**——llama-server 为独立推理进程，与 WorkBuddy 任务链内存正交（另见《内存治理方案.md》OS/模型层）。
> 本文只查 WorkBuddy 任务处理链：主进程 / 渲染进程 / Node Agent CLI / 插件进程 / 沙箱 / 浏览器 / 任务数据持久层。

## 1. 本机证据（实证）

### 1.1 进程拓扑（本次实测，PIDs 会变、角色不变）

```
WorkBuddy-app.exe  主进程 60788（commit 2.7GB）
WorkBuddy-app.exe  渲染进程 75652 + GPU 进程 28876 + 网络服务 56792 + crashpad 14244
WorkBuddy-app.exe  侧车 27688（sidecar-entry.js，--max-semi-space-size=2）
WorkBuddy-app.exe  CLI 常驻 60564（codebuddy --serve --no-session）
node.exe ×N        Agent CLI / 插件（weixinpay×5、workbuddy-sheetagent×3 等）
sandbox-center.exe 沙箱中心（崩溃循环实证，0xc0000409）
```

要点：**进程数量本身是内存乘数**。V8 参数 `--max-semi-space-size=2`（2 GB 半空间）出现在多个
Agent CLI 进程命令行，单进程堆预算显著高于常见值；插件进程任务结束不退场。

### 1.2 持久层足迹（`C:\Users\aspinacher\.workbuddy`，合计 5.70 GB / 75,071 文件）

| 路径（相对 .workbuddy） | 大小 | 文件数 | 内存含义 |
|---|---|---|---|
| `workspace\sessions\<会话>\modify_backup_v2\commits\N\snapshots` | **2.49 GB** | 12,510 | 编辑回滚快照按提交累积，无上限 |
| `traces\*` | 398 MB | 543 | 每次会话/子任务的完整 trace 落盘并常驻内存侧 |
| `subagents\*`（projects\<项目>\<会话>\subagents） | 317 MB | 2,493 | **子智能体并行产出**，逐份落盘 |
| `app\session\Cache\Cache_Data` | 165 MB | 658 | 内置浏览器会话缓存 |
| `changes-detail\<会话>` | 141 MB | 313 | 文件变更明细缓存 |
| `logs\<日期>\sdk\conversations\*.jsonl` | 106 MB | 48 | **单会话 68.6 MB + 67.4 MB 两份**（上下文累积实锤） |
| `projects\<项目>\<会话>\tool-results` | 111 MB | 4,081 | 工具结果缓存，按会话只增 |
| `file-history\<会话>` | 85.5 MB | 3,821 | 文件编辑历史 |
| `shell-snapshots` / `blobs` / `traces` 目录数 | — | 286 / 200 / 163 | 保留策略不可见 |

另：sandbox-center 日志单文件 50 MB ×5（`sandbox_center_38352_00*.log`）；D:\WorkBuddy 下
27 个任务会话目录。

## 2. 六类增长来源（按本机证据排序）

1. **任务数据缓存（最重）**：modify_backup_v2 快照 2.49 GB 是最大单一来源——每次
   文件修改生成完整快照并按 commits 累积；对应内存侧是「变更索引 + 文件树清单」常驻。
2. **上下文/日志累积**：两会话 jsonl 各 ~70 MB；sandbox 日志 50 MB×5、traces 543 份。
   长会话消息数组在渲染/CLI 进程内以解析态驻留（jsonl 70 MB → 解析态常达数百 MB）。
3. **文件处理**：file-history、changes-detail、shell-snapshots、blobs 按会话 × 项目
   双维增长，清理策略不可见。
4. **并发任务**：subagents 2493 份 + 27 个会话目录 + 8 个常驻插件进程 + 多个 V8 CLI；
   每个并发单元 = 独立上下文副本 + 独立工具结果缓冲。
5. **资源未释放**：任务结束后插件进程（weixinpay/sheetagent）、codebuddy --serve、
   sidecar、GPU/网络/crashpad 子进程不退场；崩溃—拉起循环（0xc0000409）反复重建。
6. **异常恢复**：失败任务重试时重新分配而非复用；无内存预算校验的重试直接叠加峰值。

## 3. 定位方向（怎么确认主因）

| 手段 | 做法 | 判据 |
|---|---|---|
| 进程级计数器 | typeperf 30s 采 `\Process(*)\Private Bytes`+`Working Set`+`Handle Count` | 单调增长（斜率>0、滑窗 1h 无回落）= 泄漏/累积；锯齿=缓存可控 |
| 会话 A/B | 新会话 vs 当前 70 MB 长会话，跑同一组工具 | 长会话 Private Bytes 高 2×以上 = 上下文累积 |
| 操作关联 | 内存曲线 × 操作时间戳（子代理/浏览器/大文件修改）对齐 | 哪个操作触发阶跃 = 该模块 |
| 堆快照 | Agent CLI 以 `--inspect` 启动取 heap snapshot；Electron 渲染进程开 DevTools | retained size 排名定模块 |
| 句柄/GDI | 句柄数随操作单调增 | 资源未释放（文件/位图/COM） |

## 4. 优先修复建议

**P0（立即，无需改代码）**
- 关闭空闲 WorkBuddy 实例与会话；结束任务的插件进程（weixinpay×5、sheetagent×3 常驻无意义）；
- 长会话归档新开（70 MB jsonl 是主症状之一）；
- `--max-semi-space-size=2` 的 CLI 进程批量结束，按需重启单个。

**P1（治理策略，需产品侧支持）**
- modify_backup_v2 设**快照上限 + LRU 淘汰**（单会话 ≤ 200 MB 或 ≤ 50 commits）；
- conversations jsonl **单文件 >10 MB 触发切分/压缩归档**；traces 保留 7 天/按条数；
- tool-results、subagents 产出设配额，超限转引用式（落盘句柄）而非内存驻留；
- sandbox 日志轮转 10 MB×3。

**P2（编排纪律）**
- 子代理并发 ≤2，产出后落盘释放内存句柄；
- 文件类工具走「分页读取 + 摘要入上下文」，不整文件入 prompt。

## 5. 需要检查的关键模块（按优先级）

1. `modify_backup_v2` 快照/回滚子系统（2.49 GB 来源）
2. 会话/上下文装配（conversations jsonl ↔ 内存消息数组、compaction 触发条件）
3. 插件进程生命周期（spawn/回收策略，`plugins\cache\*`）
4. Agent CLI 进程参数与堆预算（`--max-semi-space-size`）
5. sandbox-center 日志与崩溃恢复路径（50 MB 日志、0xc0000409 循环）
6. 内置浏览器 Cache_Data 与会话缓存回收

## 6. 修复后验证标准

- **72 h 进程曲线**：主渲染/CLI Private Bytes 斜率≈0（滑窗均值 ±10% 内波动），无单调爬升；
- **配额生效**：单会话 modify_backup ≤200 MB、jsonl ≤10 MB、traces 7 天、tool-results 有上限；
- **进程卫生**：任务结束 5 min 内插件/CLI 子进程退出（常驻只剩主进程+渲染+1 CLI+沙箱）；
- **系统判据**：Committed/Limit 峰值 <75%、无 Event 2004、无 Kernel-Power 41；
- **压测**：满载长会话 + 2 子代理 + 大文件编辑 30 min，内存曲线平台化而非线性增长。

## 7. 待确认信息（影响定级）

- modify_backup_v2 快照是否有产品侧保留策略（若无，即为根因，P1 升 P0）；
- 是否可调 Agent CLI 的 V8 参数与插件进程保活时长（需产品侧确认）；
- 历史数据清理需用户授权（个人数据，先出清单后执行；预估可回收 ≈4–5 GB）。