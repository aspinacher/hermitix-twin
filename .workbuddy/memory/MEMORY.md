# Hermitix Twin 项目记忆（长期）

## 项目定位
- 单体双角色串流应用：一个软件同时是 Moonlight 式 Client 与 Sunshine 式 Host；Rust + GTK4 桌面（GTK4 0.11/libadwaita），移动/鸿蒙/iOS 原生壳绑同一 Rust 核心。
- D-01 自有协议优先；D-04 Apache-2.0；范围=可玩闭环原型（跳过 M0 CI 门禁）。唯一入口端口 48010（HXP1 握手 + HXS1 流按 magic+stream 字节分流）；mDNS `_hermitix-host._tcp.local`；视频抖动缓冲 8ms（硬上限 50ms）、音频起播 30ms（10~100ms 可配）。

## 工程约定
- workspace 14 crate，`hermitix-*` 前缀；错误三层 `HermitixError`/`HermitixDomainError`/`HermitixProblem`；crate=bin=项目名 hermitix-twin（禁 hermitix-app）。
- 单实例双防护（互斥体+FindWindowW 置前+activate 守卫；设置页开关可关，HT_ALLOW_MULTI=1 旁路）；WiX 必带 `-ext WixToolset.UI.wixext`；MSI 每次 wix build 重生成 ProductCode，复建须同步 releases/README/UI验收清单/product_code.txt 四处。
- 工具链系统 stable（勿建 rust-toolchain.toml）。git 身份 aspinacher <aspinacher@qq.com>（一颗菠菜）；远端名 gitee。2026-11-30 历史手术已强推（spinach 18 提交改名、v0.2.7 zip 移出历史），**旧 SHA 全废**，映射见 docs/研发实施/git历史重写记录-2026-11-30.md。
- GTK 坑：CSS 不支持 /* */ 注释与 line-height；GTK4.24 无 outline（用 alpha(currentColor)）；glib 0.22 无 MainContext::channel（async-channel+spawn_future_local）；事件控制器回调返回 glib::Propagation；Paned 末端 Box 需 vexpand(true)；路径含零宽 U+200C（Read/Grep/Glob 绝对路径，Edit/Write 相对路径）。
- **单测落盘纪律（2026-11-30 事故后）**：测试严禁写真实数据路径——落盘用例用 HERMITIX_DATA_DIR 隔离子目录并 remove_var 收尾，其余一律内存构造（serde_json::from_str，同 IT-10/config.rs 模式）；跑完测试复扫 trust.json 无残留。
- 发布链：scripts/release.sh（测试门禁→bundle→zip+sha→manifest→commit/tag/push→Gitee Release 上传→匿名复核；GITEE_TOKEN 存 ~/.gitee_token 不进 git，无 token 以 42 停）；scripts/build_msi.sh 固化 MSI；**dist 被 gitignore，git add 需 -f**。
- **自主推进纪律（2026-12-01 用户裁决）**：需求/目标/影响范围明确时不频繁求确认——按最合理方案直接做，简述选择理由、修改内容与结果；**仅三种情况暂停询问**：①不可逆操作（强推/删历史/删 Release 等对外可见动作仍属此类、需先斩后奏前请示）②可能破坏现有代码或数据 ③存在无法判断的关键歧义。每轮迭代照常提交推送 gitee。
- **最小任务交接文档纪律（2026-12-01 用户裁决）**：每完成一个**可独立验证或交付的最小任务**后必须立即出交接文档，内容七要素=任务目标/完成范围/关键改动与决策/验证方式及结果/已知限制或风险/未完成事项/后续接手所需上下文；落点 docs/研发实施/（命名「交接-<任务主题>.md」，版本级大交接仍用 项目交接.md）。**任务未达可交付状态不提前生成**，先说明卡住的原因。

## 研发进度（里程碑）
- M1.1 握手/AEAD/TOFU/输入回传完成；M2-T01~T08 完成（单端口分流、H.264+JPEG 回退、GPU 三级捕获、音频四流、IT-01~10、bench）；PC 端 E2E 闭环（51 帧 1:1）。
- v0.4.0（2026-11-30）：UI 四页重构（远程协助/设备/设置/观看 Stack，☰ 删除并入设置页）；「刷新配对码」+30s 自动轮换（runtime host_pin 热写入，每次 accept 前重建 responder）。
- v0.4.1：清晰度/卡顿修复（默认流宽 1280→0=原生、CPU 缩放 Triangle、fps 20→30、画质 80）；CPU 原生 4K 未实测。
- v0.4.4（2026-12-01 **已上线**，tag v0.4.4，唯一在线 Gitee Release id 1389949，zip sha de989609…9f1e2cf / MSI sha 6f1e77f4…55f620fd / ProductCode {2ABB1D35-C12B-44C8-AB73-468E7D4B1FB9}；v0.4.3 Release id 1389553 已按策略删除、tag 保留）：**UI 布局重设计补做**——v0.4.2 只交付配色令牌（提交原文「保留全部类名/布局/内容/交互」），布局半边从未执行。本次：section_card 分区卡系统取代 Frame、page_header 页头体系三页统一、RA 页头部开关/计数右置、设置页六卡（新增「主机推流（视频）」节）、侧边栏品牌头（ListBox→Box）、watch-bar 表面化、status-chip pill；功能入口/信号/保存逻辑零改动；208/208+clippy 零警告+release 冒烟通过；交接文档 docs/研发实施/交接-UI布局重设计-v0.4.4.md；验收 D59。v0.4.2 前既有 GtkBox measure 告警已定位并清理（见下条）。发版链 commit：a0df123 bump → 6de8fb9/93c20db release.sh → b5e24bd 四处记录同步（README/UI验收清单/product_code.txt/dist releases）。
- v0.4.5/v0.4.6（2026-12-01 **已上线**，tag v0.4.5+v0.4.6，唯一在线 Gitee Release = v0.4.6 id 1390660；v0.4.5 Release 1390532、v0.4.4 Release 1389949 均已按策略删除、tag 保留）：**v0.4.5 = UI 文案修订 22 条（P0–P4 五级分类，fe42378）+ 纯自动发现选主重写（e368905：删手动输入主机全链路、ra_discovery_status 四态纯函数+单测、发现 ticker 恒开、设备页行点击直跳 RA 聚焦 PIN；取舍=跨网段主机不再可达，后续补法=设置页高级静态主机）**；**v0.4.6 = 冒烟告警微修**——v0.4.5 冒烟首分钟 7 行 Gtk-WARNING（0×0 预测量级联 4 + min20/natural16 告警对 1），同环境 v0.4.4 对照 5.5 分钟仅 3 条 0×0 级联→判增量来自 refresh_devices 每 3s 无条件 set_text 的反复重量排；修复=ra_disc_status/ra_dev_count 变更守卫（9da6426，Label::text() 返回 GString 用 as_str()），同窗 7→2 行、告警对消失。zip sha 23569318…de295f（0.4.5）/08cf42e9…b837447（0.4.6）；MSI sha 2726c7a4…15923d/7f1f54e2…1e53672，ProductCode {DAFF302B-26AB-47C8-9757-EA89803CA879}/{C5109C57-4722-4752-BBBD-EC21DA4665E4}。交接 docs/研发实施/交接-v0.4.5发版-v0.4.6告警微修.md；验收新增 D60/D61。
- **Gtk measure 告警基线（2026-12-01 对照复核）**：0×0 预测量级联告警（min 177 盒）在 v0.4.4/v0.4.6 release 均存在（启动 1 条 + 运行期偶发 30s 级）——v0.4.4 交接里「release 下 0 条」表述偏乐观，以本记录为准；min/natural 不一致告警对=反复重量排下游效应，变更守卫后消除；彻底清零需 widget 树遍历定位（手法见启动告警清理交接）。
- **启动 Gtk measure 告警根因与清理（2026-12-01，接 v0.4.4 遗留项，源码已提交）**：告警 `Trying to measure GtkBox for height of 0, but it needs at least N` 自 v0.3.1 Paned 起每次启动都有。**根因实证**：窗口映射前 0×0 预量级联中 GtkPaned 以 for_size=0 测量 start_child，凡 min>0 的盒即触发（Paned 换普通 Box 实验告警归零；与日志面板 end_child 可见性无关）。肇事控件=`content` 水平盒（侧边栏+Stack）。**修复**：侧边栏导航包 ScrolledWindow（propagate_natural_height(false)+Automatic 竖滚，矮窗口导航可滚）+ Paned start_child 延后挂载（timeout_add_local(0ms)，present 后同迭代挂载无闪烁）。告警 6-9→release 1 条（挂载瞬间残留，属 GTK 通用前置行为，清零需 content min=0 不可行，记录在案）。定位手法沉淀：glib log_set_writer_func（Send+Sync+AtomicBool/AtomicUsize 跨线程）+ 20ms 定时器 widget 树遍历（measure 四元组+as_ptr 对地址）。交接文档 docs/研发实施/交接-启动GTK告警清理.md。
- v0.4.3（2026-12-01 已上线，tag v0.4.3，Release id 1389553 已于 12-01 v0.4.4 发版时按「只留最新版」策略删除、tag 保留，zip sha ac34e590…1391445 / MSI sha b383a605…e0ddd / ProductCode {FDAE8A53-6472-4445-BC05-5867C89AED5D}）：互信机制 Phase 1 四层落地（DeviceIdentity/identity.key 长期身份、TrustLevel 三级+WRITE_LOCK 合并写、HELLO/ACK flags+hxp-v1t 标签+TRUST_OK 令牌免 PIN 快速通道、UI 徽标+Legacy 灰显+RePair 文案）；设计文档 v1.1；208/208 测试、clippy 零警告。坑：单进程集成测试主/客共用 identity.key 致信任条目键相同，需显式身份分染（宿主一次加载+测试换文件）。
- v0.4.2（tag v0.4.2，Release 已按策略删除）：GOP 优化+设备删除+视觉重设计；zip sha a40552bc…4deb93、MSI sha 6ce7d43d…93866c；193/193 测试、clippy 零警告。**Gitee 策略（用户裁决）：只保留最新版 Release，旧版全删（tag 保留）**。
- 历史版本细节（v0.2.x~v0.4.1 全部记录）见 README 更新日志、dist/releases/*.md、docs/研发实施/UI验收清单.md 与 .workbuddy/memory 日志，不再赘述于本档。

## 2026-11-30 晚：预置数据事故 + 登录根因链 + 互信设计
- **「客厅主机」预置数据真相**：实为 trust.rs 旧单测 `trust("dev-1", &pubkey(7), "客厅主机")` → save() 无隔离写真实 trust.json（fp([7;32])=4bb06f8e…实证），传播至 target/debug|release、dist bundle×3、target/debug/build/*/out×7、~/.config 旧版迁移源——新解包目录首跑会被 migrate_legacy_files 复制复活 = 用户设备页预置数据来源。已全清空（主目录文件备份 .bak-20261130）+ 单测内存化/隔离目录修复。zip 分发链本身干净。
- **登录失败根因（四缺口）**：G-1 握手身份每次临时生成（with_pin → generate()，主机每 accept 前重建）；G-2 TOFU 键用临时指纹（恒 New、只增不匹配）；G-3 主机侧从不记录对端信任（「互相」不成立）；G-4 无免验通道（PIN 参与密钥派生 pin_salt→HKDF 且 30s 轮换 + stop 清码）→ 重连/重启必报「配对码不匹配」。
- **《docs/研发实施/设备互信机制设计.md》v1.0**：四层方案——身份层 DeviceIdentity 长期密钥（identity.key 落盘）；信任层 TrustStore 三级 TrustLevel（Mutual/Credential/Legacy）+原子写盘+mark_mutual/touch/untrust；协议层 HELLO/ACK 尾字节信任标志位 + `hxp-v1t/*` 信任模式密钥标签 + TRUST_OK 确认帧（替代 VERIFY）；应用层互信徽标/Legacy 灰显/撤销文案。**Phase 1（任务 #18）= 登录 bug 修复**：互信免 PIN 重连、指纹 Changed 硬失败、撤销后文案「对方已取消互信，请重新配对」。

## 待办（人工项优先）
- ~~互信机制 Phase 1 实现 + Legacy 灰显 + v0.4.3 发版全链~~；~~UI 布局重设计补做 + v0.4.4 发版全链~~（2026-12-01 全部完成，唯一在线 Release = v0.4.4 id 1389949）；~~UI 文案走查 + 22 条修复~~（2026-12-01 完成：提交记录见 交接-UI文案修复-v0.4.4.md）；~~移除手动输入主机改纯自动发现选主~~（2026-12-01 完成：提交记录见 交接-自动发现选主-v0.4.4.md，209/209+clippy 零警告+release 冒烟；**取舍：跨网段主机不再可达**——手动 IP 兜底移除是用户明确取舍，后续补法=设置页高级静态主机；发现 ticker 恒开、config.auto_discover 字段保留不读兼容）；以上变更已于 2026-12-01 随 v0.4.5/v0.4.6 上线（唯一在线 Release = v0.4.6 id 1390660）。待办：登录 bug 修复真人验收（UI 清单 D56–D58 双机走查）+ v0.4.4 布局走查 D59（亮暗双主题、窄窗口卡片高度、D40–D58 回归）+ 新文案标签窄窗口折行复查 + RA 页自动发现四态实机观查（D60）+ 文案抽查处（D61）。
- 真人走查 D43–D55（GTK 双机、Tier1 D3D-aware 实体 GPU、远端按键）；MSI 代码签名（RK-05 待证书）；M3 平台铺开（鸿蒙真机 DevEco）。
- target 防回涨靠会话触发（磁盘 <30G 按 docs/研发实施/旧制品与过时文件清理方案.md 阶段 1 复清）。