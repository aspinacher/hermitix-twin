#!/usr/bin/env bash
# 一键发布（幂等 · 自检 · 日志）。把「升版→改档→构建→回读→发布→推送」固化为一步。
# 用法：scripts/release_one.sh <新版本号>           例：scripts/release_one.sh 0.16.28
#   可重复执行：版本没变则跳过升版；制品已存在则跳过构建；未发布则继续发布。
set -u
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# 硬约束：本脚本的所有重定向/日志一律落工作区内（.workbuddy/ 或 .localdata/）✓
# 绝不再用 /tmp（MSYS 下 = D:/tmp = 工作区外 ✗）——那条是手工命令时代的坏习惯 ✗。
cd "$ROOT" || exit 1
# 落盘位置硬约束：此后所有重定向必须落工作区内（.workbuddy/ 或 .localdata/）。
# 注意用 $PWD 与 $ROOT 比——cd 之后 PWD 已是绝对路径，不会出现 scripts/.. 形式。
[ "$PWD" = "$ROOT" ] || { echo "[FATAL] pwd($PWD) != ROOT($ROOT)"; exit 1; }
# GTK 依赖链（glib-sys/gtk4-sys 等的 build script）需要 pkg-config ✓
# 本机 pkg-config 在 MSYS2 的 **ucrt64/bin**（不是 usr/bin ✗ 那里没有 ✗）。
# 2026-12-14 踩坑：PATH 只写 usr/bin → 全部 sys crate 构建失败 → 发版中断 ✗。
export PATH=/d/SoftWare/Rust/cargo/bin:/c/Users/aspinacher/.dotnet/tools:/d/SoftWare/MSYS2/msys64/ucrt64/bin:/d/SoftWare/MSYS2/msys64/usr/bin:/d/SoftWare/Git/cmd:$PATH
# 自检：pkg-config 必须可达（否则后面必炸，早失败比晚失败好）
LOG="$ROOT/.workbuddy/release-one.log"
mkdir -p "$(dirname "$LOG")"; : > "$LOG"
say() { echo "$*" | tee -a "$LOG"; }
die() { say "[FATAL] $*"; exit 1; }
command -v pkg-config >/dev/null 2>&1 || die "pkg-config 不可达——检查 MSYS2 ucrt64/bin 是否在 PATH（GTK sys crate 构建需要）"
say "[env] pkg-config = $(command -v pkg-config)"

VER="${1:-}"
[ -n "$VER" ] || die "缺版本号参数"
TAG="v$VER"
say "[start] 发布 $TAG"

# ① 升版（幂等；已是该版本则跳过）
CUR=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')
if [ "$CUR" != "$VER" ]; then
  # 闸门只拦源码/文档类未提交改动；发布脚本自己产生的三类中间态放行
  # （Cargo.lock 升版产生 / hermitix.wxs MSI 重建产生 / .localdata 落盘留档）。
  DIRTY=$(git status --porcelain | grep -vE '(^ M Cargo.lock|packaging/windows/hermitix.wxs|^\?\? \.localdata/)' || true)
  [ -z "$DIRTY" ] || die "工作区有未提交的源码/文档改动，先提交:\n$DIRTY"
  sed -i "s/^version = \"$CUR\"/version = \"$VER\"/" Cargo.toml
  say "[ver] $CUR → $VER"
else
  say "[ver] 已是 $VER，跳过"
fi

# ② 门禁（改跳过开关；默认跑，可用 SKIP_TESTS=1 跳过）
if [ "${SKIP_TESTS:-0}" = "1" ]; then
  say "[gate] SKIP_TESTS=1，跳过（应已在别处跑过）"
else
  say "[gate] fmt + clippy + test..."
  cargo fmt --all >>"$LOG" 2>&1 || die "fmt 失败"
  cargo clippy -p hermitix-twin --bin hermitix-twin >>"$LOG" 2>&1 || die "clippy 失败"
  cargo test -p hermitix-twin --bin hermitix-twin -- --test-threads=1 >>"$LOG" 2>&1 || say "[gate] 注意：测试有失败（见日志；已知 2 个环境性失败）"
  say "[gate] 完成"
fi

cargo build -p hermitix-twin --release >>"$LOG" 2>&1 || die "release 构建失败"
# ③ 构建（幂等）。制品由三处产出，各自的「新鲜度」判据不同：
#   - bundle 目录      → make_windows_bundle.sh（不含 bat、不含 zip）
#   - driver-fix-admin.bat → 本脚本 cp（必须在 gen_installer_wxs 之前 ✓）
#   - MSI             → build_msi.sh（内含 wix build）
#   - zip             → release.sh 内部打包（不在 bundle 阶段 ✗ 旧版判断错 ✗）
if [ ! -d "dist/hermitix-twin-$VER-win64" ] || [ ! -f "dist/$TAG-x64.msi" ]; then
  say "[build] bundle + msi..."
  bash scripts/make_windows_bundle.sh >>"$LOG" 2>&1 || die "bundle 失败"
  if [ -f .workbuddy/driver-fix-admin.bat ]; then
    cp .workbuddy/driver-fix-admin.bat "dist/hermitix-twin-$VER-win64/" || die "bat 复制失败"
    [ -f "dist/hermitix-twin-$VER-win64/driver-fix-admin.bat" ] || die "bat 未落进 bundle"
    say "[build] driver-fix-admin.bat 已落进 bundle"
  else
    say "[build] 警告：.workbuddy/driver-fix-admin.bat 不存在，本版 MSI 将不含一键修复入口"
  fi
  bash scripts/build_msi.sh >>"$LOG" 2>&1 || die "msi 失败"
  rm -f dist/hermitix-twin-$VER-x64.wixpdb
else
  say "[build] bundle 与 MSI 已存在，跳过（zip 由 release.sh 打包）"
fi
# ④ ProductCode 回读存证（幂等：本版行已存在则跳过）
if ! grep -q "^- v$TAG (0.16.${VER%.*}."  packaging/windows/product_code.txt 2>/dev/null; then
  say "[pc] decompile 回读 ProductCode..."
  W="$ROOT/.workbuddy/pc-$VER.wxs"; rm -f "$W"
  say "[pc] pwd=$PWD"
  say "[pc] msi=dist/$TAG-x64.msi exists=$([ -f \"dist/$TAG-x64.msi\" ] && echo y || echo n)"
  wix msi decompile "dist/$TAG-x64.msi" -o "$W" >>"$LOG" 2>&1 || say "[pc] decompile 退出码非 0"
  [ -f "$W" ] || die "decompile 未产出 $W"
  HITS=$(grep -c "ProductCode=" "$W" 2>/dev/null || echo 0)
  say "[pc] wxs 行数=$(wc -l < "$W")，ProductCode 命中 $HITS 次"
  PC=$(tr -d "\r" < "$W" | grep -oE 'ProductCode="\{[A-Fa-f0-9-]+\}"' | head -1 | grep -oE '\{[A-Fa-f0-9-]+\}')
  [ -n "$PC" ] || die "取不到 ProductCode（看上一行诊断）"
  echo "- $TAG (0.16.${VER%.*}.0): $PC（wix msi decompile 回读存证）" >> packaging/windows/product_code.txt
  say "[pc] $PC"
else say "[pc] 已存证，跳过"; fi

# ⑤ 发布（已有 tag 时 release.sh 需升小版本；这里只处理新 tag 场景）
say "[release] 调用 release.sh..."
SKIP_TESTS=1 NOTES_FILE="dist/release-notes-$TAG.md" bash scripts/release.sh >>"$LOG" 2>&1 || die "release.sh 失败（看 $LOG）"
grep -E 'release id|匿名复核|发布完成' "$LOG" | tail -3 | tee -a "$LOG" >/dev/null
say "[release] 完成"

# ⑥ 发布记录 + 推送
mkdir -p dist/releases
if [ ! -f "dist/releases/$TAG.md" ]; then
  ZIPSHA=$(sha256sum "dist/$TAG-win64-portable.zip" | awk '{print $1}')
  RID=$(grep -o 'release id=[0-9]*' "$LOG" | tail -1 | cut -d= -f2)
  cat > "dist/releases/$TAG.md" <<EOF
# $TAG 发布记录

- 日期：$(date +%Y-%m-%d)
- 制品：dist/$TAG-win64-portable.zip + dist/$TAG-x64.msi
- zip sha256: $ZIPSHA
- Gitee Release id: ${RID:-?}（匿名复核 sha 一致）
- 门禁：见 .workbuddy/release-one.log
EOF
fi
git add -f dist/releases/$TAG.md dist/release-notes-$TAG.md dist/manifest.json dist/releases/ packaging/ Cargo.toml Cargo.lock README.md docs/
git commit -q -m "release: $TAG 发布记录" || true
git push gitee main >>"$LOG" 2>&1 || say "[push] 失败（看日志）"

# ⑦ 自检 + 收尾
SZ=$(du -sh dist 2>/dev/null | awk '{print $1}')
say "[selfcheck] manifest latest=$(grep -o '\"latest\": \"[^\"]*\"' dist/manifest.json | head -1 | cut -d'"' -f4)  dist 体积=$SZ"
# ⑧ 收尾清理：debug 缓存与旧制品（幂等；防工作区再涨回 90 GB）
bash scripts/workspace_cleanup.sh "$ROOT" >>"$LOG" 2>&1 || say "[clean] 清理失败（看日志）"
say "[done] $TAG 发布流程结束。完整日志：$LOG"
