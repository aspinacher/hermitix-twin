#!/usr/bin/env bash
# make_windows_bundle.sh — 制作 Windows 便携 bundle（dist/）。
#
# 产物布局（与 Inno Setup 安装源一致）：
#   dist/hermitix-twin-<版本>-win64/
#     hermitix-twin.exe           主程序（release，项目名=可执行文件名）
#     *.dll                       GTK4 运行时闭包 + VC 运行时（app-local）
#     share/glib-2.0/schemas/     GSettings 编译 schema（libadwaita 设置读取）
#     share/icons/{Adwaita,...}   Adwaita 图标主题（侧栏 symbolic 图标，app-local）
#     lib/gdk-pixbuf-2.0/...      pixbuf 加载器（SVG 图标等）
#     LICENSE.txt / THIRD-PARTY.txt / README.txt
#
# 用法：scripts/make_windows_bundle.sh
# 环境变量：GTK4_BIN（gvsbuild bin 目录；默认自动探测 WinGet 包）
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"

# ---- GTK 运行时目录（WinGet gvsbuild 包）----
if [[ -z ${GTK4_BIN:-} ]]; then
    GTK4_BIN=$(ls -d "$LOCALAPPDATA/Microsoft/WinGet/Packages/wingtk.gvsbuild.GTK4_"*/bin 2>/dev/null | head -1 || true)
fi
[[ -n ${GTK4_BIN:-} && -d $GTK4_BIN ]] || { echo "找不到 GTK4 运行时，请设置 GTK4_BIN" >&2; exit 1; }
echo "GTK 运行时: $GTK4_BIN"

# ---- 版本与输出目录 ----
VERSION=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')
OUT="dist/hermitix-twin-$VERSION-win64"
rm -rf "$OUT"
mkdir -p "$OUT"

# ---- 主程序 ----
cargo build -p hermitix-twin --release
cp target/release/hermitix-twin.exe "$OUT/"

# ---- GTK 运行时 DLL 闭包 ----
bash scripts/gtk_bundle_closure.sh "$GTK4_BIN" target/release/hermitix-twin.exe dist/.closure.txt
while read -r dll; do cp "$GTK4_BIN/$dll" "$OUT/"; done < dist/.closure.txt
rm -f dist/.closure.txt

# ---- VC 运行时（app-local 部署，无需用户机装 VCRedist）----
for crt in VCRUNTIME140.dll VCRUNTIME140_1.dll MSVCP140.dll; do
    src="/c/Windows/System32/$crt"
    [[ -f $src ]] && cp "$src" "$OUT/" || echo "警告: 系统缺少 $crt（若最终机无 VCRedist 会启动失败）" >&2
done

# ---- GSettings 编译 schema（gtk/libadwaita 运行时读取）----
mkdir -p "$OUT/share/glib-2.0/schemas"
cp "$GTK4_BIN/../share/glib-2.0/schemas/gschemas.compiled" "$OUT/share/glib-2.0/schemas/"

# ---- gdk-pixbuf 加载器（SVG 图标）----
mkdir -p "$OUT/lib/gdk-pixbuf-2.0/2.10.0/loaders"
cp "$GTK4_BIN/../lib/gdk-pixbuf-2.0/2.10.0/loaders.cache" "$OUT/lib/gdk-pixbuf-2.0/2.10.0/"
cp "$GTK4_BIN/../lib/gdk-pixbuf-2.0/2.10.0/loaders/"*.dll "$OUT/lib/gdk-pixbuf-2.0/2.10.0/loaders/"

# ---- Adwaita 图标主题（v0.4.9：侧栏 symbolic 图标；app-local 自包含，
#      不依赖用户机/系统 GTK 包——便携运行时 UI::register_local_icon_theme
#      会注册 exe 同级 share/icons 为搜索路径）----
mkdir -p "$OUT/share"
cp -r "$GTK4_BIN/../share/icons/Adwaita" "$OUT/share/icons/" 2>/dev/null || {
  echo "警告: 复制 Adwaita 图标主题失败——侧栏图标将不可见" >&2
}
cp -r "$GTK4_BIN/../share/icons/hicolor" "$OUT/share/icons/" 2>/dev/null || true

# ---- license / 说明 ----
cp packaging/windows/LICENSE.txt "$OUT/"
cp packaging/windows/THIRD-PARTY.txt "$OUT/"
cp README.md "$OUT/README.txt"

# ---- 汇总 ----
COUNT=$(find "$OUT" -type f | wc -l)
SIZE=$(du -sh "$OUT" | cut -f1)
echo "bundle 完成: $OUT（$COUNT 文件，$SIZE）"