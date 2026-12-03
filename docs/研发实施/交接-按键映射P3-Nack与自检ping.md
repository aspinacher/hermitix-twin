# 交接-按键映射P3（配置模型/设置页/Nack回执链/自检ping）

> 版本线：v0.7.1 之后的开发批，未发版。提交：`5c05e76`（P3 core+runtime+UI 三件套）、`1b0c4c2`（P3 收口：Nack 回执链 + 自检 ping）。均已推送 gitee main。

## 1. 任务目标

按键映射 P3 按设计文档 4.3–4.6 完成三项交付：

1. **配置模型**：一条映射从「纯字符串」升级为结构化 `KeyBinding{from, to}`，旧格式自动迁移，文本视图每行 `源=目标` 可人读可编辑，落库前整表校验。
2. **设置页三件套**：组合录制、生效键表 TextView、行内校验红字（任务 #29）。
3. **报障修复（修 A6）**：用户配错映射时静默「按键没反应」—— 主机注入失败经 Nack 回执告知客户端，并提供「自检 ping」一键验证全部映射是否在对端生效（任务 #30）。

## 2. 完成范围

- `crates/hermitix-core`：`keybinding.rs` 新增 `KeyBinding`/`parse_binding_text`/`render_bindings_text`/`migrate_legacy_keymap`/`validate_binding_table`/`probe_event_for`/`PROBE_KEY`；`model.rs` 的 `InputEvent::Nack` 加 `reason` 字段。
- `crates/hermitix-transport`：`secure.rs` 的 `InputNack{seq, reason}` 取代裸 seq；`SecureNackSender::send_nack`/`SecureNackReceiver::feed_packet|recv` 全链带原因；`SecureInputSender::send_tracked` 回传 seq。
- `crates/hermitix-twin/src/runtime.rs`：主机注入失败回 Nack；client 分流 `StreamKind::InputResult` → `UiMessage::InputNack`；`Runtime::send_input_tracked`。
- `crates/hermitix-twin/src/ui.rs`：自检 ping 按钮 + 100ms 超时轮询 + Nack 消费 + 汇总文案；`App.probe_run/probe_status` 字段。
- `crates/hermitix-input`：防御性忽略 Nack 的 `reason`（一行）。

不在本批范围：P4 组合工具条（#10 后续）、真人双机走查。

## 3. 关键改动与决策

| # | 决策点 | 选择 | 理由 |
|---|---|---|---|
| D1 | Nack 载荷演进 | `InputEvent::Nack{seq, reason}` + `#[serde(default)]` | 旧端（无 reason）载荷仍可解析为空串；不引入旧分支代码 |
| D2 | 自检探针键 | `PROBE_KEY = "f12"` | 协议键名表内 + 主机 `key_from_name` 表内 + 应用默认不绑定任何动作，探针不触发副作用 |
| D3 | 探针内容 | `Chord{目标.mods, Some(f12), Tap}` | 同时验证修饰位与键名两条失败面；裸修饰目标（无键位）也套 f12，保证 seq 可回执 |
| D4 | 探针来源 | 从**已保存配置**发（`start_probe_from_ui` 读 `config.keybindings`），非 TextView 现解析 | 与「保存即生效」语义一致；未保存的编辑不入检；规避 `Rc<App>` 不可字段赋值（初版 `emit_probes(view,...)` 的坑） |
| D5 | 失败汇总出口 | `summarize_probe_run`（nacked ∪ pending，排序去重） | 初版两个出口并存导致「最后一条 Nack 覆盖前几条只报一行」；统一后 `probe_timeout_rows` 删除（summarize 的超集），dead_code 清零靠出口统一而非 allow |
| D6 | 超时时延 | `PROBE_TIMEOUT_MS = 2000`（100ms 轮询粒度） | Nack 走 UDP 尽力通道，局域网往返远低于此；2s 兼顾慢主机与丢包容忍 |
| D7 | 未连接自检 | `u32::MAX` 哨兵 seq 入表，`row: None` | 配置级条目不产生幽灵行号；超时收口仍报「未生效」但行号列表为空 |

## 4. 验证方式及结果

- `cargo test --workspace --all-targets -- --test-threads=1`：**314 passed / 0 failed**（较上批 +9：ui 3、core 3、transport 1 更新 + 承前 2）。
- `cargo clippy --workspace --all-targets -- -D warnings`：零告警（修 `bind_instead_of_map`：`or_else`→`map_err`）。
- 新增/更新单测清单：
  - `ui::tests::probe_result_text_covers_three_semantics`：无映射引导 / 全部生效 / 失败列行号带原因。
  - `ui::tests::summarize_probe_run_merges_nacked_and_pending`：Nack 行 ∪ 在途行并集排序去重；仅 Nack 无在途仍报。
  - `ui::tests::summarize_probe_run_skips_config_level_entries`：`row: None` 不入行号。
  - `core` 3 个：`PROBE_KEY` 双侧 `valid_key_name`；探针 = 目标修饰 + Tap；裸修饰目标套 f12。
  - `secure.rs nack_stream_roundtrip_and_replay_rejected`：断言 `InputNack{seq, reason}` 与重放拒绝。

## 5. 已知限制或风险

1. **Nack 尽力而为**：走 UDP 无重传，主机崩/网断时自检只能靠 2s 超时报「未生效」——文案是「未在对端生效」，语义上覆盖了这条路径，但用户无法区分「主机拒绝」与「网络丢失」。
2. **`seq` u32 截断**：`InputNack.seq` 取 `u64 as u32`（secure.rs `send_nack`）。仅 8G 帧后才可能回绕碰撞，且碰撞后果仅是红字行号错配，不影响功能正确性。
3. **自检须先连接**：未连接时全部探针以哨兵入表，状态行显示已发送数但结论只能等超时。
4. **P4 未做**：组合工具条（Alt+Tab/CAD/Win+L/Win+D/PrtSc）尚未实现，当前这些系统组合只能靠映射表逐条自建。

## 6. 未完成事项

- **#10 P4**：组合工具条（方案 4.1 L2 固定集；Q2 已拍板「常规态顶栏常显可折叠；沉浸态随鼠标唤起」；边界表 4.7 待实现）。
- **真人走查**：按键映射验收用例 1–5（需双机或本机 host+client）+ v0.7.1 七条沿承。
- 探针行为目前无「主机侧日志」——主机 `logsink::push_ui` 只报注入失败，不报探针收到，后续可在 `run_host_input` 对 `PROBE_KEY` 事件打 Info 便于对拍。

## 7. 后续接手所需上下文

- 设计依据：R5 文档「按键映射」章节（4.3 配置模型 / 4.4 迁移 / 4.5 Nack 分类 / 4.6 修 A6 自检）。
- Nack 链路四段固定路径，改任一勿漏其他：host `run_host_input` 注入失败 → `SecureNackSender::send_nack(last_packet_seq, e, peer)` → client `run_client_frames` 的 `StreamKind::InputResult` 分流 → `UiMessage::InputNack` → `App::on_input_nack`。
- UI 状态机集中在 `ui.rs` `impl App`：`start_probe_from_ui` / `finish_probe` / `on_input_nack` + 三个纯函数（`probe_result_text` / `summarize_probe_run` / `summarize` 前的 row 归一）。改逻辑先改纯函数并补单测，再接 UI。
- 门禁命令沿用：`cargo test --workspace --all-targets -- --test-threads=1`、`cargo clippy --workspace --all-targets -- -D warnings`。