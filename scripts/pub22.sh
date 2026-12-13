#!/usr/bin/env bash
cd /d/WorkSpace/hermitix-twin
export PATH=/d/SoftWare/Rust/cargo/bin:/c/Users/aspinacher/.dotnet/tools:/d/SoftWare/MSYS2/msys64/usr/bin:/d/SoftWare/Git/cmd:$PATH
git config --global --add safe.directory /d/WorkSpace/hermitix-twin 2>/dev/null || true
# 版本升到 0.16.22
sed -i 's/^version = "0.16.21"/version = "0.16.22"/' Cargo.toml
grep -m1 '^version' Cargo.toml
# README 版本行（插在 v0.16.21 行前）
awk '{ if ($0 ~ /^\*\*v0\.16\.21/) { print "**v0.16.22（本地开发中 ✓ 未发布 ✓）**：**虚拟鼠标端到端打通** —— 客户端打开权限对齐 Sunshine 官方实现（`CreateFileW` 用 `dwDesiredAccess=0`）：UMDF 设备对象 DACL 拒绝对 GENERIC_READ|WRITE 的打开，而 HID IOCTL 走共享模式检查、access=0 下 GetAttributes/GetPreparsedData/SetFeature 全部可用；旧客户端因此报「未找到设备」。另：vmouse 安装前先移除旧 devnode，保证 HID 子 PDO 完整创建。真机实测：设备在线、移动/滚轮全部通过、光标真实移动。"; print } else { print } }' README.md > /tmp/rm.md && mv /tmp/rm.md README.md
grep -m1 'v0.16.22' README.md | head -c 120
echo
# 验收清单版本段
awk '{ if ($0 ~ /^## 本轮制品记录（v0\.16\.21/) { print "## 本轮制品记录（v0.16.22，2026-12-13 · 虚拟鼠标端到端打通）"; print "- 版本要点：R-206 ✓ 客户端 CreateFileW 改 dwDesiredAccess=0（对齐 Sunshine 官方实现 ✓）✓ vmouse install 前先 remove_device 保证 HID 子 PDO 完整创建 ✓ 根因文档：docs/交付成果/专题-驱动修复-第五轮-鼠标端到端打通-2026-12-13.md"; print "- 验收点：hermitix-twin.exe vmouse probe 应报「虚拟鼠标设备在线」✓ vmouse selftest 应报「selftest OK」✓ 设置页打开自动检测后鼠标行显示就绪 ✓ 游戏内鼠标可用 ✓"; print } else { print } }' docs/研发实施/UI验收清单.md > /tmp/ck.md && mv /tmp/ck.md docs/研发实施/UI验收清单.md
grep -m1 'v0.16.22，' docs/研发实施/UI验收清单.md | head -c 100
echo
echo '=== full release (gitee) ==='
export GITEE_TOKEN=$(cat scripts/.gt5 2>/dev/null || echo '')
rm -f scripts/.gt5
if [[ -z $GITEE_TOKEN ]]; then echo NO_TOKEN; exit 0; fi
cat > dist/release-notes-v0.16.22.md <<'NEOF'
# v0.16.22 发布说明（2026-12-13）

## 虚拟鼠标端到端打通（真机实测全绿）

- 客户端 CreateFileW 改用 **dwDesiredAccess=0**（对齐 Sunshine 官方实现）：UMDF 设备对象 DACL 拒绝对 GENERIC_READ|WRITE 的打开，而 HID IOCTL 走共享模式检查，access=0 下 GetAttributes / GetPreparsedData / HidP_GetCaps / HidD_SetFeature 全部可用。
- vmouse 安装前先移除旧 devnode（幂等）：只改注册表 + disable/enable 不会创建 HID 子 PDO，remove 后重建才完整生成 HID 子设备 + Mouse 类子设备。
- 真机实测：probe 报「虚拟鼠标设备在线」；selftest 打开成功、移动/滚轮全部通过；GetCursorPos 前后对比确认**光标真实移动**。
- 根因文档：docs/交付成果/专题-驱动修复-第五轮-鼠标端到端打通-2026-12-13.md

## 质量门禁

- cargo test 单线程 428 passed / 0 failed / 2 ignored；clippy 0 warning；fmt exit 0
NEOF
NOTES_FILE=dist/release-notes-v0.16.22.md bash scripts/release.sh > /tmp/rf22.log 2>&1; echo RELEASE_EXIT=$? >> /tmp/rf22.log
tail -14 /tmp/rf22.log
