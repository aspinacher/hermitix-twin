# UI验收清单-制品记录-中期（分1/2 · 本轮制品记录（v0.4.7，2026）

> 按规则 22（单文档 ≤15,000 UTF-8 字节）拆出。母文件为索引。

# UI 验收清单 · 制品与批次记录（制品记录-中期）

> 自 `UI验收清单-制品记录存档.md` 拆出（规则 22）。

## 本轮制品记录（v0.4.7，2026-12-01）

- 文件：`dist/hermitix-twin-v0.4.7-win64-portable.zip`（v0.4.7 界面可读性 + 登录引导卡窄窗口适配 + 主机可用性修复版）
- 内容：39 文件（主程序 + GTK4/VC 运行时闭包 30 DLL + schema/pixbuf），ZIP 根目录 `hermitix-twin-0.4.7-win64/`（打包时断言）。
- ZIP 大小：16,139,278 字节。
- SHA-256：`de535a2313eaf5fb6c4e9ee52ef8d40afc7e8992b2d20169492aff7505cbb9c3`。
- MSI：`dist/hermitix-twin-v0.4.7-x64.msi`（12,566,528 字节；scripts/build_msi.sh 构建、wixpdb 生成即删；per-user、可选安装位置；未签名，RK-05 待证书；ProductCode {8BA9BD8C-974F-4109-A5EB-8EB6E6AA9B22} 存证 packaging/windows/product_code.txt，UpgradeCode {1E556DBD-0F62-6654-6DAD-718C60483AB8} 未变；SHA-256 `d59a4a4c47313391ffc4deb0ce6ddf2881c076d5ae8aa6ba5b2bdee0ea7a335d`，匿名下载复核一致）。
- 状态：tag v0.4.7 与 main 已推 gitee（6648c25 可读性+引导卡 / 815bdf1 主机可用性 / da772fa 文档 / 4e79d97 版本 bump / f4eadc2 manifest 与发布记录 / cdd6c77 上传与匿名复核记录；本提交同步五处记录）；manifest latest=0.4.7；**Gitee Release 已上线（id 1391289，zip + MSI 双附件，匿名复核 sha 均与本地一致）**；按「只留最新版」策略 v0.4.6 Release（id 1390660）已删除（tag 保留）。
- 本版特有验证：全 workspace **211/211**（含瞬态连接重置 / 回环判定 2 新增单测；live 网络项 ignored）；新版工具链 clippy 零警告；集成关键测试连跑 8 轮零偶发（修复前约 60% 复现失败）；release exe 冒烟通过（主窗口标题 Hermitix Twin、进程零残留、stderr 2 条 Gtk-WARNING=v0.4.6 已记录基线非新增）；trust.json 复扫无新增残留。
- 未覆盖（自动测试不可替代）：D62–D64 真人/双机走查（13px 下限与 opacity 阶梯亮暗双主题截屏、CJK 字体一致性、错误红双主题辨识、引导卡窄窗口四控件完整、同机自连必成、杀客户端后主机不休）、D56–D58 互信走查双机实测、D59 布局走查、D43–D55 既有 GTK 走查、双机首帧/发现稳定性、Tier1 D3D-aware 实体 GPU、远端按键注入、CPU 路径原生 4K 实测、MSI 代码签名（RK-05 待证书）。

## 本轮制品记录（v0.4.6，2026-12-01）

- 文件：`dist/hermitix-twin-v0.4.6-win64-portable.zip`（v0.4.6 冒烟告警微修版 = v0.4.5 全部内容 + set_text 变更守卫）
- 内容：39 文件（主程序 + GTK4/VC 运行时闭包 30 DLL + schema/pixbuf），ZIP 根目录 `hermitix-twin-0.4.6-win64/`（打包时断言）。
- ZIP 大小：16,134,180 字节。
- SHA-256：`08cf42e9f1ce001b61f2a9f72022d624cb109e4cdeb9a01ee0dee1491b837447`。
- MSI：`dist/hermitix-twin-v0.4.6-x64.msi`（12,541,952 字节；scripts/build_msi.sh 构建、wixpdb 生成即删；per-user、可选安装位置；未签名，RK-05 待证书；ProductCode {C5109C57-4722-4752-BBBD-EC21DA4665E4} 存证 packaging/windows/product_code.txt，UpgradeCode {1E556DBD-0F62-6654-6DAD-718C60483AB8} 未变；SHA-256 `7f1f54e251c7d68396dac424e98a5069efaab94cde1f218999be627c61e53672`）。
- 状态：tag v0.4.6 与 main 已推 gitee（9da6426 守卫修复 / 64e6690 版本 bump / fab0bb8 v0.4.5 记录同步 / be755a7 manifest 与发布记录 / c024844 上传与匿名复核记录；本提交同步四处记录）；manifest latest=0.4.6；**Gitee Release 已上线（id 1390660，zip + MSI 双附件，匿名复核 sha 均与本地一致）**；按「只留最新版」策略 v0.4.5 Release（id 1390532）已删除（tag 保留）。
- 本版特有验证：全 workspace **209/209**（live 网络项 ignored）；新版工具链 clippy 零警告；冒烟 Gtk measure 告警同环境对照 7 行/5 事件（v0.4.5 发布件）→ 2 行/2 事件（本版；剩余=启动 0×0 级联残留【v0.4.4 同款既有】+ 状态行 1→3 行真实文本切换）；release exe 冒烟通过（主窗口标题 Hermitix Twin、进程零残留）；trust.json 复扫无新增残留。
- 未覆盖（自动测试不可替代）：D60/D61 双机真人走查（四态发现状态行复现 + 下线主机清空 + 文案抽查处）、D59 布局走查（亮/暗双主题）、D56～D58 互信走查双机实测、D43～D55 既有 GTK 走查、双机首帧/发现稳定性、Tier1 D3D-aware 实体 GPU、远端按键注入、CPU 路径原生 4K 实测、MSI 代码签名（RK-05 待证书）。

## 本轮制品记录（v0.4.5，2026-12-01）

- 文件：`dist/hermitix-twin-v0.4.5-win64-portable.zip`（v0.4.5 界面文案修订 + 纯自动发现选主版）
- 内容：39 文件（主程序 + GTK4/VC 运行时闭包 30 DLL + schema/pixbuf），ZIP 根目录 `hermitix-twin-0.4.5-win64/`（打包时断言）。
- ZIP 大小：16,132,166 字节。
- SHA-256：`2356931855d4c9507351d0c9762e979c9da171e5866eea4490486bf0bfde295f`。
- MSI：`dist/hermitix-twin-v0.4.5-x64.msi`（12,554,240 字节；scripts/build_msi.sh 构建、wixpdb 生成即删；per-user、可选安装位置；未签名，RK-05 待证书；ProductCode {DAFF302B-26AB-47C8-9757-EA89803CA879} 存证 packaging/windows/product_code.txt，UpgradeCode {1E556DBD-0F62-6654-6DAD-718C60483AB8} 未变；SHA-256 `2726c7a499dbdbf8dfdd986477c02e15cc557f6cb6a61b045002361ad158923d`）。
- 状态：tag v0.4.5 与 main 已推 gitee（fe42378 文案修复 / e368905 自动发现 / ffa4e34 版本 bump / 476772a manifest 与发布记录 / eefa056 上传与匿名复核记录；本提交同步四处记录）；manifest latest=0.4.5；**Gitee Release 已上线（id 1390532，zip + MSI 双附件，匿名复核 sha 均与本地一致）**；按「只留最新版」策略 v0.4.4 Release（id 1389949）已删除（tag 保留）。
- 本版特有验证：全 workspace **209/209**（live 网络项 ignored）；新版工具链 clippy 零警告；release exe 冒烟通过（主窗口标题 Hermitix Twin、进程零残留）。
- 未覆盖（自动测试不可替代）：D60/D61 双机真人走查（四态发现状态行复现 + 下线主机清空 + 文案抽查处）、D59 布局走查（亮/暗双主题）、D56～D58 互信走查双机实测、D43～D55 既有 GTK 走查、双机首帧/发现稳定性、Tier1 D3D-aware 实体 GPU、远端按键注入、CPU 路径原生 4K 实测、MSI 代码签名（RK-05 待证书）。

## 本轮制品记录（v0.8.0，2026-12-04）

- 文件：`dist/hermitix-twin-v0.8.0-win64-portable.zip`（v0.8.0 按键映射 Keymap 重构 P2–P4：三层按键分配 / 结构化配置与迁移 / 设置页按键配置 UI / Nack 回执链与自检 ping / 组合工具条 + PrtSc 字典扩展与对拍护栏）
- 内容：bundle 目录（主程序 + GTK4/VC 运行时闭包 + schema/pixbuf + Adwaita/hicolor 图标主题），ZIP 根目录 `hermitix-twin-0.8.0-win64/`（打包时断言）。
- ZIP 大小：18,863,822 字节。
- SHA-256：`d0b8138755c56fdabdbfaef5e773d3754e72722b52f07b3a9434316b69299dda`。
- MSI：`dist/hermitix-twin-v0.8.0-x64.msi`（14,836,376 字节；scripts/build_msi.sh 构建；per-user、可选安装位置；未签名，RK-05 待证书；ProductCode {00A15C8C-159E-4796-A03D-B76449CEC5CF} 存证 packaging/windows/product_code.txt（旧 {0CBD3A13-F045-4FE4-AAA6-78BC921CCDB3} 降入历史），UpgradeCode 未变；SHA-256 `df14cd1dcab4f2b6cee7df27e59c07b51a20baac7fc321ef9a058ebea31615fc`）。
- 状态：tag v0.8.0 与 main 已推 gitee（8995f8b manifest 与发布记录 / f69387f 上传与匿名复核记录 / 71d6955 MSI 构建、ProductCode 存证与双附件复核记录；本提交同步五处记录）；manifest latest=0.8.0；**Gitee Release 已上线（id 1404090，zip + MSI 双附件，匿名复核 sha 均与本地一致）**；按「只留最新版」策略 v0.7.1 Release（id 1403889）已删除（tag 保留）。本版经 scripts/publish.sh 一键编排发布（全链无人工干预一次通过）。
- 本版特有验证：全 workspace **320/320**（2 ignored：live 网络项）；clippy 零告警；zip 首条目断言、双附件匿名复核 sha 均一致；GUI 冒烟通过（HERMITIX_DATA_DIR 隔离数据目录，窗口标题「Hermitix Twin」单份、图标搜索路径注册、Host 广播 48010、跨 1 分 40 秒无崩溃、退出后进程零残留；冒烟后台任务退出码 127 系外部 Stop-Process 强制终止所致（stdout/stderr 均空，非应用崩溃）。注：本机 48010 TCP 监听被第三方 sunshine 实例占用，与冒烟进程无关）；P2/P3/P4 各批单测与交接文档齐备（交接-按键映射P3-Nack与自检ping / 交接-按键映射P4组合工具条）。
- 未覆盖（自动测试不可替代）：顶部「v0.8.0 待真人验收项」六条（组合修饰不丢 / 旧配置迁移 / 设置页 UI / Nack 与自检 / 组合工具条，尤其工具条用例 5）+ v0.7.1 七条、v0.7.0 HDR 五条、v0.6.0 五条沿承；MSI 安装/卸载链真机；MSI 代码签名（RK-05 待证书）。GUI 冒烟建议：解压 zip 启动核对窗口标题「Hermitix Twin」单份、跨 30s+ 无崩溃、进程零残留。

## 追加批次记录（输入能力位尾字节扩展，2026-12-04，非发布制品）

- 背景：v0.8.0 发版后的**代码追加批次**（未重打包 zip/MSI，制品 hash 与上方 v0.8.0 记录不变）。
- 内容：主机「不支持集」预探测 + ACK 输入能力位尾字节 + 组合工具条置灰预提示（详见 `docs/研发实施/交接-按键映射P4组合工具条.md` §8）。
- 改动层：`hermitix-input`（`probe_host_unsupported_mods`）→ `hermitix-session`（ACK 44→45 字节、`ACK_INPUT_CAP_FLAG_NO_WIN`、`HandshakeOutcome::host_input_caps`、`HandshakeResponder::with_input_caps_probe`）→ `hermitix-twin` runtime（`host_input_caps_bits` + `UiMessage::HostInputCaps` + responder 装探针）→ ui（`apply_combo_host_caps` / `send_combo` 入口拒绝 / `stop_session` 复位）。
- 协议兼容：尾部滚动扩展，每段「长度不够 = 安全默认值」；旧客户端按 44 字节解析，尾字节被忽略——**新旧混连握手不受影响**。
- 门禁：全 workspace **327/327**（2 ignored：live 网络项）；clippy 零告警。
- 状态：本次追加批次改动的提交已推 gitee main；Release/制品不重发（沿用 v0.8.0 id 1404090）。

## 本轮制品记录（v0.7.1，2026-12-04）

- 文件：`dist/hermitix-twin-v0.7.1-win64-portable.zip`（v0.7.1 五项报障修复：登录健壮化三层 / 更新链嵌套与生效 / 输入线程优先级 / 分辨率模糊指引 / 登录页堆叠布局）
- 内容：bundle 目录（主程序 + GTK4/VC 运行时闭包 + schema/pixbuf + Adwaita/hicolor 图标主题），ZIP 根目录 `hermitix-twin-0.7.1-win64/`（打包时断言）。
- ZIP 大小：18,821,643 字节。
- SHA-256：`ddd44836c4c7f070975affda6334d81640dba35fed52fb7c95e175b21c768154`。
- MSI：`dist/hermitix-twin-v0.7.1-x64.msi`（14,791,320 字节；scripts/build_msi.sh 构建；per-user、可选安装位置（默认装 D 盘，INSTALLFOLDER 覆盖）、未签名，RK-05 待证书；ProductCode {0CBD3A13-F045-4FE4-AAA6-78BC921CCDB3} 存证 packaging/windows/product_code.txt（旧 {9D922920-6B1D-4F35-B408-6CB9D63B7A86} 降入历史），UpgradeCode 未变；SHA-256 `6652c27078c71ed3a04f9927b3694b4a2c42d9199b2de2307d19aeba29ac3951`）。
- 状态：tag v0.7.1 与 main 已推 gitee（6a3c5f4 修复合集 / dd93d0a 交接文档 / c17c247 dist 清理 / b005034+4861140 C 盘治理 / f21618e 发布记录）；manifest latest=0.7.1；**Gitee Release 已上线（id 1403889，zip + MSI 双附件，匿名复核 sha 均与本地一致）**；按「只留最新版」策略 v0.7.0 Release（id 1402935）已删除（tag 保留）。本版经 scripts/publish.sh 一键编排发布（第二/三次一键实跑之一，全链无人工干预一次通过）。
- 本版特有验证：全 workspace **275/275**（2 ignored：live 网络项）；clippy 零警告；zip 首条目断言、双附件匿名复核 sha 均一致；dist 发布后自动 prune 验证（只留当前版 bundle + zip + MSI，archive/releases 下 git 跟踪制品零误伤）；update 链 robocopy 三行终态由单测锁死（`replace_step_never_mirrors_and_excludes_user_data` 重写为三行统一断言）。
- 未覆盖（自动测试不可替代）：顶部「v0.7.1 待真人验收项」七条 + v0.7.0/v0.6.0/v0.5.4/v0.5.3 待真人验收项沿承；MSI 安装/卸载链真机；MSI 代码签名（RK-05 待证书）。GUI 冒烟建议：解压 zip 启动核对窗口标题「Hermitix Twin」单份、跨时段无崩溃、进程零残留。

