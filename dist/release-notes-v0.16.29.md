# v0.16.29 发布说明（2026-12-15）

## 修正发布缺陷：一键修复入口回来了

0.16.28 的 zip/MSI 漏掉了 `driver-fix-admin.bat`（bundle 被清理脚本重建后 bat 丢失）。
本版把「bat 落进 bundle」变成 **bundle 脚本自己的职责**，并重新验证：

- zip 解包可见 `driver-fix-admin.bat`；
- MSI decompile 命中 1 处 `driver-fix-admin`（安装版同样带一键修复入口）。

## 附带

- 加固 gen_installer_wxs.sh 与 build_msi.sh：wxs 落盘位置改为写临时副本再构建，
  规避文件锁（WIX0001）导致的构建失败；连续失败自动重试。
- 其余功能与 0.16.28 完全一致（两个驱动横幅拆分、文案去啰嗦、驱动提权假失败修复）。

## 质量门禁

- cargo test 单线程 427 passed / 2 failed；clippy 0 warning；fmt exit 0
- 剩余 2 个失败为多观看者收帧用例等帧超时（桌面冻结致产帧为 0），与本版无关。
