# 交接文档：启动期 Gtk-WARNING（measure height 0）清理

> 交付日期：2026-12-01 · 状态：**已完成并推送（源码，未发版）** · 前置：《交接-UI布局重设计-v0.4.4》§5 遗留项

## 1. 任务目标

消除每次启动 stderr 上的周期性 `Gtk-WARNING: Trying to measure GtkBox ... for height of 0, but it needs at least N` 噪声。该告警自 v0.3.1（Paned 版底部布局）起持续存在，历史会话记录（ projects jsonl 全文检索）实证 v0.4.2 时代冒烟即有 4~12 次，v0.4.4 布局重设计冒烟 9 次——仅 stderr 可见、无功能影响，但长期未定位根因。

## 2. 完成范围

**唯一改动代码文件：`crates/hermitix-twin/src/ui.rs`（+29 / −3 行）**。无协议、无 session/runtime、无功能逻辑改动；无版本号变更；无制品。

## 3. 关键改动与决策

**根因定位（实证，非猜测）**：
1. 用 glib `log_set_writer_func` 回调 + widget 树遍历探针（临时代码，已删除），在告警抛出的同一时刻按指针地址锁定肇事 widget = **`content` 水平盒**（侧边栏 + Stack，build() 内）：min=自然=184px。
2. 逐级下钻：栈页逐个 measure 比对 → 设置页顶层盒 min=177 是主导；侧边栏根盒 min=184。
3. **判定实验（二择一实锤）**：把 `win.set_child` 的 `log_pane` 临时换成普通 Box → 告警数 **6-9 → 0**。即：**窗口映射前的 0×0 预测量级联中，GtkPaned 以 for_size=0 测量 start_child，凡是最小高度 >0 的盒都触发 GTK 内部告警**（属 GTK4 Paned 的通用前置映射行为，非本应用逻辑缺陷；把日志面板 visible/hidden 两态都测过，与 end_child 可见性无关）。

**两处修复**：
1. **侧边栏导航包进 ScrolledWindow**（`propagate_natural_height(false)` + `vscrollbar_policy(Automatic)` + `vexpand(true)`）：导航 ListBox 不再把「品牌头 + 3 行」完整最小高度（184px）上报给外层；侧边栏自身最小高度趋零。附带收益：矮窗口下导航可滚动（D59 窄窗口走查更稳）。
2. **Paned 的 start_child（内容区）延后挂载**：build() 内只挂 `end_child`（状态栏）并把 Paned 挂上窗口；`content` 经 `glib::timeout_add_local(0ms)` 在 `win.present()` 之后的同一主循环迭代挂载。预量级联发生时 Paned 尚无该子件 → 根因消失；挂载与首帧绘制同迭代，**无空窗闪烁**（本机冒烟截图时序验证：窗口首次出现即带完整内容）。

**残留**：挂载瞬间窗口尚未取得首次分配，仍会产生 1~2 条同类告警（release 1 条 / debug 2 条，原 6-9 条）。进一步清零需让 content 最小高度=0（不可行：Stack 内页面有真实内容最小高度）或延后到首次真实分配之后挂载（有空窗闪烁风险，否决）。**残留噪声属开发者可见的 stderr 级，发布版用户不可见**，记录在案不再追。

## 4. 验证方式及结果

| 验证项 | 命令/方法 | 结果 |
| --- | --- | --- |
| 编译 | `cargo build -p hermitix-twin` | 零警告 |
| Clippy | `cargo clippy -p hermitix-twin --all-targets` | 零警告 |
| 全 workspace | `cargo test --workspace` | **208 passed / 0 failed**（与基线持平） |
| Release 构建 | `cargo build -p hermitix-twin --release` | Finished release |
| 冒烟（release） | PowerShell 启动 5s 后 taskkill | 标题 Hermitix Twin、responding=True、**零残留**、零 CSS 解析错误、零其他 Gtk-WARNING、真实配置目录零污染；**measure 告警 9 → 1** |
| 冒烟（日志区展开态） | HERMITIX_DATA_DIR 隔离目录 + config.json `log_area_visible:true` | 同样通过；告警数 8 → 2；验证与日志面板形态无关 |
| 对照实验 | Paned 换普通 Box（临时） | 告警 0——根因判定依据，实验后已还原 |

## 5. 已知限制或风险

1. **残留 1~2 条告警**（挂载瞬间、for_size=0、min>0 的通用行为）：发布版不可见；如未来 GTK 版本修复或调整 Paned 预量行为，可随之清零。
2. **延后挂载的时序依赖**：`timeout_add_local(0ms)` 在 present 后同一迭代执行；若未来把 win.present() 移到其他位置或改启动时序，需复查 content 仍在首帧前挂载（否则可能闪烁）。
3. 侧边栏 ScrolledWindow 引入 `Automatic` 竖滚动条：窄窗口时侧边栏出现滚动条属预期行为，D59 走查时顺带确认观感。

## 6. 未完成事项

- 无阻断项。后续若接到「stderr 必须全零」的诉求，唯一干净路径是绕过 Paned 重做日志面板分隔（牺牲拖拽调高）或在 GTK 层 patch，性价比低，不建议。

## 7. 后续接手所需上下文

- **代码位置**：`ui.rs` build() 内 `log_pane.set_end_child` 附近的延后挂载块（注释标记「启动告警治理」）；`build_sidebar` 尾部 nav_scroll 包裹块。
- **排查方法沉淀**（可复用于任何 GTK4 启动告警定位）：`glib::log_set_writer_func` 注册写回调（注意：MESSAGE 字段 + `value_str()` 返回 Option；回调须 Send+Sync，跨线程共享用 AtomicUsize/AtomicBool；只能注册一次）→ 命中目标消息即置位 → 主循环 20ms 定时器里遍历 widget 树（`first_child/next_sibling` + `measure(Vertical,-1)` + `as_ptr() as usize` 对地址），即可在告警瞬间抓出肇事控件。注意 gtk4 0.11 的 `measure` 返回四元组（min, nat, min_baseline, nat_baseline）。
- **与 v0.4.4 布局重设计的关系**：本清理是该交接 §5 第 2 条遗留项的销账；分区卡/页头等布局改动未回退。源码版本号仍 0.4.3，两者都随下次发版 bump。
- 验证口令：`cargo test --workspace`（208）+ release exe 冒烟（stderr `Gtk-WARNING` 计数应 ≤ 2）。