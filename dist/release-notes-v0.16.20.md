# v0.16.20 发布说明（2026-12-13）

## 驱动管理列表式重构（用户反馈：两个驱动要完全分开 / 屏幕空间浪费 / 界面注释太多）

- 设置页「驱动管理」改为**一个驱动一行**的列表：行内自带实时状态 + 一键操作，结果在该行独占显示
  - 虚拟显示器驱动：**一键安装**（装设备 → 等控制接口 → 建虚拟屏）/ **一键修复**（先卸后装 + 建屏）/ **一键卸载**（零残留：卸全部 INF 副本 + 删已装 UMDF DLL）
  - 虚拟鼠标驱动：**一键安装** / **一键卸载**
- 「一次装两个」入口从驱动卡移除（保留在协助页横幅，全新机器一把装完）
- 各驱动说明收进悬停提示；总判定行与 5 秒后台轮询移除；行状态点后真复检、初值子线程探测
- 后端新增 `install_display` / `reinstall_display` / `uninstall` op，与 `install_all` 共用同一条显示器安装链；CLI 与 UI 同一实现（`hermitix-twin.exe vdd <op>`）
- 驱动操作结果保持三态（完成 / 部分完成 / 失败），按钮在异常路径也恢复

## 质量门禁

- `cargo test -p hermitix-twin --bin hermitix-twin -- --test-threads=1`：427 passed / 0 failed / 2 ignored
- `cargo clippy` 0 warning；`cargo fmt --all -- --check` exit 0
- 源码级守卫：零混装、恰好两行、载荷契约、无常驻轮询、按钮异常路径恢复（settings_driver_tests / cli_tests）

## 真机验收

见 `docs/交付成果/v0.16.20-真机验收操作清单.md`（8 步）。
