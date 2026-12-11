# UI 验收：历史制品记录（v0.16.2 / v0.16.3）

> 本册由 `docs/研发实施/UI验收清单.md` 按**规则 22**拆出 ✓（母件连续补版后复超 15,360 B ✗）✓。
> 母件保留 v0.16.4 ~ v0.16.9 与本轮验收要点 ✓；本册存 v0.16.2/v0.16.3 两版 ✓。

## 本轮制品记录（v0.16.3，2026-12-11）

- 制品：`dist/hermitix-twin-v0.16.3-win64-portable.zip`（27271486 字节，sha256 `308dccb180d024e30b5ff7b02ec73257057a2cd950cc6c02daf1a8fdf886e70d`）；`dist/hermitix-twin-v0.16.3-x64.msi`（21468072 字节，sha256 `303f505420f8a562f76543c4269200652339895dd20da67824260b84029a3dfb`）
- ProductCode `{C4CC28DE-03B5-4356-AEE7-1C891C98BBC4}`（wix msi decompile 回读存证 ✓）；UpgradeCode 未变 ✓
- **远端已发布** ✓：tag v0.16.3 ✓；Gitee Release **id 1435243** ✓（zip + MSI 附件 ✓ 均经**匿名下载复核** ✓）✓
- manifest latest=0.16.3 / min_supported=0.16.2 ✓（门槛取上一版 ✓）
- 本版要点：调研成果落码 ✓ —— **七步安装链**（新增 ①b store 核对 ✓）✓ / **两段式卸载**（枚举全部 INF 副本 ✓ + 删已装 UMDF DLL ✓）✓ / 错误码**都带下一步** ✓ / 「导证书≠能装」边界写明 ✓
- 门禁：cargo test --workspace --all-targets exit 0（0 failed）；clippy 0 warning；fmt exit 0
- 待真人验收 → [UI验收清单-验收要点-v0.16.0-2026-12-10.md](UI验收清单-验收要点-v0.16.0-2026-12-10.md) ✓；**本版新增观测点** ✓：卸载应显示**两行** ✓（「已卸载全部 N 个副本：…」✓ + 「已删除已安装的驱动 DLL：…」✓）✓
## 本轮制品记录（v0.16.2，2026-12-11）

- 制品：`dist/hermitix-twin-v0.16.2-win64-portable.zip`（27270456 字节，sha256 `ef5b6372376f4d730cdb929fb2ace606ad32ed44244af91a1e78a7c03996b2b2`）；`dist/hermitix-twin-v0.16.2-x64.msi`（21468072 字节，sha256 `7dbdd7cc058db1b9f5be3dd7f4d50c5f407d9a871de2a806aee5aa8f3df48f73`）
- ProductCode `{E4273287-B555-40A1-9698-4FF382162883}`（wix msi decompile 回读存证 ✓）；UpgradeCode 未变 ✓
- **远端已发布** ✓：tag v0.16.2 ✓；Gitee Release **id 1435195** ✓（zip + MSI 附件 ✓ 均经**匿名下载复核** ✓）；GitHub 同同步 ✓
- manifest latest=0.16.2 / **min_supported=0.16.1** ✓（门槛取上一版 ✓ 不追平 ✓ → 0.16.1 用户不被挡 ✓）
- 本版要点：修掉独立复核抓出的**两处高危** ✓（卸载鼠标驱动**不再卸错显示器包** ✓ / 安装成功判定**纳入控制接口就绪态** ✓）+ **四处中等奖** ✓（鼠标状态与 CLI **带原因** ✓ / `summary()` 增第三档「包在但接口不在→指重装/重启」✓ / 更新闸门 `min_supported` ✓ 判定与文案 ✓）✓
- 门禁：cargo test --workspace --all-targets exit 0（0 failed）；clippy 0 warning；fmt exit 0
- 待真人验收 → [UI验收清单-验收要点-v0.16.0-2026-12-10.md](UI验收清单-验收要点-v0.16.0-2026-12-10.md) §四~§十 ✓（**驱动安装六步链** ✓ / **两驱动分栏** ✓ / **三态成功提示** ✓ / **卸载鼠标驱动应显示 zakovirtualmouse 发布名** ✓ —— 本轮高危修复的真体验证点 ✓）
