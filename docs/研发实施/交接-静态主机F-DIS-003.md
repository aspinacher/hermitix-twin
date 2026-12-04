# 交接-静态主机F-DIS-003

> 日期：2026-12-04｜任务：F-DIS-003 静态主机（跨网段兜底）｜状态：已完成（代码合入 main，随下次发版发布）

## 1. 任务目标

补 v0.4.5 起「跨网段主机不再可达」记录在案的需求空白（功能点清单 F-DIS-003 P0 项的手动地址入口部分）：mDNS 自动发现不可用时（不同子网 / AP 隔离 / 对端经 Tailscale、WireGuard 等隧道接入），用户可在设置页手工登记主机地址并照常连接。实现形态遵循 v0.4.4 交接既定补法——**设置页高级选项「静态主机」，不回退到表单行**；自动发现仍是第一路径，本功能只增补不替代。

## 2. 完成范围

| 层 | 内容 |
| --- | --- |
| `hermitix-core` config | `StaticHost{name,addr,port}` 结构；`Config.static_hosts`（serde default 空，旧配置零迁移）；`parse_static_host` 纯函数（IP/域名/IPv6 方括号字面量 + 可选 `:端口`，缺省 48010，范围 1–65535，非法输入显式报错）；`add_static_host`（addr:port 去重，重复添加刷新名称；上限 `STATIC_HOSTS_MAX`=16，超出显式拒绝不静默丢条目）；`remove_static_host`（幂等）；`static_host_for`（回查） |
| `hermitix-twin` runtime | `Runtime::start_client` 增 `host_port: u16` 参数（0=协议默认端口语义回落 `bind_port()`），握手目标 `hs_target` 取该端口；三处集成测试调用点同步补 0 |
| `hermitix-twin` ui | `COMBO_STATIC_PREFIX`（`static:`）+ `static_combo_id`/`parse_static_combo_id` 纯函数；`device_combo_signature` 纳入静态主机（三段签名）；`rebuild_ra_device_combo` 合并静态主机条目（📌 标注，与在线发现条目同址去重，发现路径优先）；combo changed 静态分支：从配置回查条目 → 装配 `selected_host`（port=登记值，caps=role=static）→ 连接即就绪；设置页新增「静态主机」分区（general 卡后）：提示行 + 地址/名称输入 + 添加按钮 + 回车即添加（Rc 共享同一链路）+ 行内删除 + 即时保存并同步下拉（清 `ra_combo_sig` 强制重建） |
| i18n | zh-CN/en 双表新增 `sec.static`（「静态主机（跨网段）」/ "Static hosts (cross-subnet)"） |

## 3. 关键改动与决策

- **D1 入口形态**：设置页分区而非远程协助页表单行（v0.4.4 交接既定裁决——「若后续要补，应做成设置页高级选项，而不是回到表单行」）。添加后下拉可选，远程协助页保持零配置动线。
- **D2 端口语义**：`Runtime::start_client` 新增端口参数而非在 UI 层拼 `addr:port` 字符串——地址与端口类型分离，0 值统一回落协议默认端口；发现主机传 `DeviceInfo.port`（mDNS 报文端口），静态主机传登记端口。
- **D3 下拉 id 编码**：`static:{addr}:{port}`，解析按 `rsplit_once(':')`（容忍 IPv6 冒号）；签名防抖沿用三段拼接，静态主机进出/端口变化触发重建、改名不触发（id 才是候选键）。
- **D4 上限拒绝不丢数据**：与授权记录「超限丢最旧」不同——静态主机是用户显式录入数据，超出 16 台显式报错提示先删旧条目（反「静默丢用户数据」）。
- **D5 信任链零改动**：互信判定恒按长期公钥（TOFU/互信账本），与地址来源无关——静态主机与发现主机握手、PIN、免 PIN 快速通道完全同构，无新增协议面。
- **D6 即时同步**：设置页增删后清 `ra_combo_sig` 并立即重建下拉（不等 3s 发现节拍）；删除条目后若该主机正被选中，下一轮 3s 重建自然移除（changed 处理器回查配置 miss 时禁连接按钮，不残留陈旧选中）。

## 4. 验证方式及结果

| 验证项 | 结果 |
| --- | --- |
| `hermitix-core` config 单测 | 新增 4 例：roundtrip+旧配置缺字段默认空 / `parse_static_host` 接受面（IPv4/域名/IPv6/可选端口/空白容错）/ 拒绝面（空输入/端口越界/URL/路径/空格）/ 增删查去重与上限拒绝 |
| `hermitix-twin` ui 单测 | 新增 2 例：`static_combo_id` 往返与非法 id 拒绝 / `device_combo_signature` 静态主机进出改名端口变化语义 |
| 全 workspace 门禁 | **333 passed / 0 failed / 2 ignored**（327 + 6 新增；live 网络项 2 ignored 沿承） |
| clippy | `--workspace --all-targets -D warnings` 零告警 |
| 编译 | `cargo check -p hermitix-twin` 通过 |

## 5. 已知限制或风险

- **二维码入口未做**：F-DIS-003 的「二维码配对」（`hxp://pair/v1`，SAS6）属独立协议面（交互重设计评审已标注「扫码需二维码库，M4+ 推迟」），本批次只做手动地址入口。
- **无连通性预探测**：`parse_pair_uri` 设计中的 5s 端口探测未实现——静态主机连接失败走既有超时/重试/分类报错链（3 次退避重试 + 失败分类），用户通过 tooltip「连接失败请确认隧道/路由可达」获得指引。
- **置灰/预探测不适用**：静态主机经 ACK 输入能力位与其他主机同样获得组合工具条预提示（同链自动生效），无特殊处理。
- **UI验收清单.md 为混合编码文件**：本批次记录以 append-only 方式追加至文末（不重排既有 GBK mojibake 段）。

## 6. 未完成事项

- 真人走查（GTK 层，需双机或隧道环境）：设置页添加/非法输入拒绝/下拉 📌 条目/跨网段实连/删除即时移除/同址去重——已登记 UI验收清单追加批次记录 ⑦。
- F-DIS-003 二维码配对入口（独立分期）。
- 下次发版时本特性随制品上线（README「当前状态」已加「v0.8.0 后追加」段说明）。

## 7. 后续接手所需上下文

- 需求出处：`docs/需求细化/功能点清单.md` F-DIS-003；既定补法出处：`docs/研发实施/交接-自动发现选主-v0.4.4.md` §5、`docs/研发实施/交接-v0.4.5发版-v0.4.6告警微修.md` §5（「跨网段主机不可达（设计取舍，后续补法=设置页高级『静态主机』）」）；跨网段依赖用户自带隧道：`docs/总体纲要/关键决策清单.md` D-11。
- 关键符号：`hermitix_core::config::{StaticHost, parse_static_host, STATIC_HOSTS_MAX, Config::add_static_host/remove_static_host/static_host_for}`；`ui.rs::{COMBO_STATIC_PREFIX, static_combo_id, parse_static_combo_id, device_combo_signature(3 参), rebuild_ra_device_combo(4 参), rebuild_static_ui}`；`runtime.rs::Runtime::start_client(host_port 参数)`。
- 下拉选中静态主机 → `selected_host` 装配 `DeviceInfo{port=登记端口, caps="role=static"}` → `start_client`（App）取 `d.port` 传 `connect_to_host` → `Runtime::start_client` 端口直通 `hs_target`。改任一层签名时须同步对端。
- 设置页「静态主机」分区位置：`build_settings_page` 内 `general_card` 之后、`auth_card` 之前；`rebuild_static_ui` 为分区内部函数（重建列表 + 清签名 + 立即重建下拉）。
