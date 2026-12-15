#!/usr/bin/env bash
# build_msi.sh — MSI 安装器一键构建（制度化：原发布记录里的「MSI 补建」手工三步）。
#
# 完成：bundle 校验 → WiX 定义生成（gen_installer_wxs.sh）→ wix build →
# sha256 → 删除 wixpdb 中间产物（生成即删）→ 打印存证与记录提示。
#
# 设计边界：
#   - 只读 Cargo.toml 版本号，产物命名与 release.sh 完全一致；
#   - wix build 会用固定 UpgradeCode（packaging/windows/upgrade_code.txt），
#     ProductCode 每次重新生成——升级链不依赖它，回读存证即可；
#   - bundle staging 默认保留（当前版 bundle 是《构建发布》§10 复现链的一环）；
#     HT_CLEAN_STAGING=1 时构建完成后一并删除（zip+MSI 均已含其全部内容）。
#
# 用法：
#   scripts/build_msi.sh                    # 对 dist/hermitix-twin-<版本>-win64 构建
#   HT_CLEAN_STAGING=1 scripts/build_msi.sh # 构建后删 staging，dist 只留 zip/MSI
#
# 环境：Git Bash（Windows）；需 wix（WiX v4）在 PATH。

set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"

# 自备 PATH ✓（2026-12-12 修 ✓ 与 release.sh 同因 ✓）：wix 装在 .dotnet/tools ✓
# 不配 PATH 就报「找不到 wix」✗（本版 v0.16.11 首撞 ✓）✓。
for d in "/c/Users/aspinacher/.dotnet/tools" "/d/SoftWare/Git/cmd" \
         "/d/SoftWare/Rust/cargo/bin" "/d/SoftWare/MSYS2/msys64/ucrt64/bin" \
         "/d/SoftWare/MSYS2/msys64/usr/bin" "/c/Program Files/Git/cmd"; do
  [[ -d $d ]] && export PATH="$d:$PATH"
done

log()  { printf '\033[36m[msi]\033[0m %s\n' "$*"; }
warn() { printf '\033[33m[msi]\033[0m %s\n' "$*" >&2; }
die()  { printf '\033[31m[msi]\033[0m %s\n' "$*" >&2; exit 1; }

[[ -f Cargo.toml ]] || die "必须在仓库根目录运行"
VERSION=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')
[[ $VERSION =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "Cargo.toml version 不是三段式: $VERSION"
WXS="packaging/windows/hermitix.wxs"
BUILD_LOG="$ROOT/.workbuddy/wix-build.log"
BUNDLE="dist/hermitix-twin-$VERSION-win64"
MSI="dist/hermitix-twin-v$VERSION-x64.msi"
TAG="v$VERSION"

command -v wix >/dev/null 2>&1 || die "找不到 wix（WiX v4 CLI）——MSI 构建需要它"
[[ -d $BUNDLE ]] || die "bundle 不存在: $BUNDLE（先跑 scripts/make_windows_bundle.sh）"

log "版本 $VERSION  bundle=$BUNDLE"

# ---- 1. 生成 WiX 安装定义 -----------------------------------------------------
bash scripts/gen_installer_wxs.sh "$BUNDLE" packaging/windows/hermitix.wxs

# ---- 2. 构建 MSI（-ext 必须带 UI 扩展，否则报 WIX0200）------------------------
# 2026-12-15 修 ✗：wix 以**只读**方式打开 wxs；若那一刻有别的进程（杀毒/IDE/git）
# 占着句柄 → WIX0001「cannot access ... being used by another process」（栈里伪装成
# XmlDownloadManager.GetStream 网络错 ✗ 实为文件锁 ✗）。对策：拷一份无锁副本再 build ✓。
log "构建 MSI"
rm -f "$MSI"
WXS_TMP="${WXS}.build-copy"
cp -f "$WXS" "$WXS_TMP" || die "wxs 拷贝失败"
trap 'rm -f "$WXS_TMP"' EXIT
ok=0
for attempt in 1 2 3; do
  rm -f "$MSI"
  if wix build -ext WixToolset.UI.wixext "$WXS_TMP" -o "$MSI" -arch x64 >>"$BUILD_LOG" 2>&1; then ok=1; break; fi
  log "wix build 第 $attempt 次失败，2s 后重试"
  sleep 2
done
[ "$ok" = "1" ] || { tail -20 "$BUILD_LOG" >&2; die "MSI 构建三次均失败"; }
rm -f "$WXS_TMP"
trap - EXIT
[[ -f $MSI ]] || die "MSI 未生成: $MSI"

# ---- 3. wixpdb 生成即删（WiX 链接中间产物，MSI 之后无用途）--------------------
rm -f dist/hermitix-twin-v$VERSION-x64.wixpdb

# ---- 4. sha256 + 大小 ---------------------------------------------------------
SHA=$(sha256sum "$MSI" | cut -d' ' -f1)
SIZE=$(stat -c %s "$MSI" 2>/dev/null || stat -f %z "$MSI")
log "MSI 就绪：$MSI（$SIZE 字节）"
log "sha256=$SHA"

# ---- 5. 存证提示 ---------------------------------------------------------------
cat <<HINT
下一步建议（发布记录维护）：
  1) wix msi decompile $MSI -o /tmp/decompiled.wxs && grep ProductCode /tmp/decompiled.wxs
     → 更新 packaging/windows/product_code.txt（UpgradeCode 固定不变）
  2) dist/releases/$TAG.md 补 MSI 段（大小/sha/特性）
  3) README 与 docs/研发实施/UI验收清单.md 的制品引用同步 sha
HINT

# ---- 6. 可选：清 staging -------------------------------------------------------
if [[ ${HT_CLEAN_STAGING:-0} == 1 ]]; then
  log "HT_CLEAN_STAGING=1：删除 bundle staging（zip+MSI 均含其全部内容）"
  find "$BUNDLE" -type f -delete 2>/dev/null || true
  find "$BUNDLE" -mindepth 1 -type d -empty -delete 2>/dev/null || true
  rmdir "$BUNDLE" 2>/dev/null || warn "staging 目录未删净（可能有非文件条目），请手工复查"
  [[ -d $BUNDLE ]] || log "staging 已删除"
else
  log "保留 bundle staging（HT_CLEAN_STAGING=1 可构建后删除）"
fi
log "完成：$TAG MSI"