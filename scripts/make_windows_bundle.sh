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
#     drivers/                       驱动载荷（ZakoVDD.inf/.cat/.cer/.dll + ZakoVirtualMouse.*）
#
# 用法：scripts/make_windows_bundle.sh [输出目录]
#   输出目录默认为 dist/hermitix-twin-<版本>-win64；可传参另指定（默认目录被运行中的
#   实例占用时 rm -rf 会报 Device or resource busy，2026-12-09 实测）。
# 环境变量：GTK4_BIN（gvsbuild bin 目录；默认自动探测 WinGet 包）
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"

# **自备 PATH** ✓（2026-12-13 修 ✗）：闭包脚本依赖 `objdump` 解析导入表 ✓
# 而本脚本**没有自备 PATH** ✗ → 由 release.sh 调用时 PATH 里有 objdump 能跑 ✓
# 单独跑 / PATH 不全时 objdump 找不到 ✗ → imports_of 返回空 ✗ → 闭包只剩 3 个 DLL ✗
# → bundle 缺整个 GTK 运行时 ✗（本机实测：7 MB vs 正常 64 MB ✗）✓。
# MSYS2 ucrt64/bin 提供 objdump；Git cmd 提供 git（不直接用但保持与其他脚本一致 ✓）。
for d in "/d/SoftWare/MSYS2/msys64/ucrt64/bin" "/d/SoftWare/MSYS2/msys64/usr/bin" \
         "/d/SoftWare/Git/cmd" "/c/Program Files/Git/cmd"; do
    [[ -d $d ]] && export PATH="$d:$PATH"
done

# ---- GTK 运行时目录（WinGet gvsbuild 包）----
# ---- GTK 运行时目录 ----
# 候选顺序（2026-12-05 v0.11.0：WinGet gvsbuild 包目录已损坏成幽灵条目——
#   列得出目录、读不到文件（ls -d 通配仍命中，-d 判断也为真），GitHub 下载
#   被网络阻断无法重装；故候选必须**以真实文件校验**（libgtk-4-1.dll 存在），
#   再用 MSYS2 ucrt64 同源 GTK4 4.24.2（布局同为 bin/lib/share））：
#   1. GTK4_BIN 显式指定；
#   2. WinGet gvsbuild 包 bin（含 libgtk-4-1.dll 才认）；
#   3. MSYS2 ucrt64/bin。
if [[ -z ${GTK4_BIN:-} ]]; then
    for c in "${LOCALAPPDATA:-/c/Users/aspinacher/AppData/Local}/Microsoft/WinGet/Packages/wingtk.gvsbuild.GTK4_"*/bin; do
        [[ -f $c/libgtk-4-1.dll ]] && { GTK4_BIN=$c; break; }
    done
fi
if [[ -z ${GTK4_BIN:-} || ! -f $GTK4_BIN/libgtk-4-1.dll ]]; then
    for c in "/d/SoftWare/MSYS2/msys64/ucrt64/bin" "$HOME/scoop/apps/msys2/current/ucrt64/bin"; do
        [[ -f $c/libgtk-4-1.dll ]] && { GTK4_BIN=$c; break; }
    done
fi
[[ -n ${GTK4_BIN:-} && -f $GTK4_BIN/libgtk-4-1.dll ]] || { echo "找不到 GTK4 运行时，请设置 GTK4_BIN" >&2; exit 1; }
echo "GTK 运行时: $GTK4_BIN"

# ---- 版本与输出目录 ----
VERSION=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')
OUT=${1:-"dist/hermitix-twin-$VERSION-win64"}
rm -rf "$OUT"
mkdir -p "$OUT"

# ---- 驱动载荷（协议功能的自包含安装依赖）----
# 程序侧的「一键安装驱动」只认两种位置：发布形态 <exe>/drivers/*.inf，开发形态仓库 .driver/*。
# 少了本段，发布包安装后必然报「找不到随包分发的 ZakoVDD.inf——无法自包含安装」（2026-12-09 实测）。
# INF 用 SourceDiskFiles 引用同目录的 DLL、CatalogFile 引用同目录的 .cat，因此四件套必须同放。
DRV_OUT="$OUT/drivers"
mkdir -p "$DRV_OUT"
copy_driver_set() {
    local src_dir=$1 stem=$2 got=0 f
    for f in "$stem.inf" "$stem.cat" "$stem.cer" "$stem.dll"; do
        if [[ -f "$src_dir/$f" ]]; then
            cp "$src_dir/$f" "$DRV_OUT/"
            got=$((got+1))
        fi
    done
    if [[ $got -ne 4 ]]; then
        echo "驱动载荷不完整：$src_dir/$stem.*（找到 $got/4）——拒绝产出会装不上的包" >&2
        exit 1
    fi
    echo "驱动载荷：$stem（$src_dir → $DRV_OUT）"
}
# 显示器驱动（ZakoVDD）与虚拟鼠标驱动（ZakoVirtualMouse）。
# 注意：alt/ 里的 catalog 文件名是小写 zakovdd.cat，而 INF 写的是 ZakoVDD.cat；
# Windows 文件名不区分大小写，但为了与 INF 引用一致，统一落成 INF 里的名字。
if [[ -f "$ROOT/.driver/alt/zakovdd.cat" && ! -f "$ROOT/.driver/alt/ZakoVDD.cat" ]]; then
    cp "$ROOT/.driver/alt/zakovdd.cat" "$ROOT/.driver/alt/ZakoVDD.cat"
fi
copy_driver_set "$ROOT/.driver/alt" ZakoVDD
copy_driver_set "$ROOT/.driver/vmouse" ZakoVirtualMouse

# ---- 主程序 ----
if [[ "${SKIP_CARGO:-0}" == "1" ]]; then echo "SKIP_CARGO=1：跳过 cargo build"; elif [[ -f target/release/hermitix-twin.exe ]] && [[ -z "$(find crates -name "*.rs" -newer target/release/hermitix-twin.exe -print -quit)" ]]; then echo "target/release/hermitix-twin.exe 已比全部源码新 ✓ 增量跳过 cargo build"; else cargo build -p hermitix-twin --release; fi
cp target/release/hermitix-twin.exe "$OUT/"

# ---- GTK 运行时 DLL 闭包 ----
bash scripts/gtk_bundle_closure.sh "$GTK4_BIN" target/release/hermitix-twin.exe dist/.closure.txt
# **必须跳过空行** ✓（2026-12-13 修 ✗）：闭包文件末行/中间的空行会让 $dll 为空
# → cp "$GTK4_BIN/" 变成**拷贝整个 bin 目录** → cp 无 -r 直接失败 → bundle 中断 ✗
while read -r dll; do
    [[ -n $dll ]] || continue
    cp "$GTK4_BIN/$dll" "$OUT/"
done < dist/.closure.txt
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
# v0.5.4 修复「侧栏图标全部异常」：图标主题必须落成
# $OUT/share/icons/<主题名>/ 子目录——add_search_path(share/icons) 之后
# GTK 只在搜索路径下按含 index.theme 的子目录识别主题。此前直接
# cp -r .../Adwaita "$OUT/share/icons/" 且 share/icons 尚不存在时，
# MSYS2 cp 把 Adwaita 的内容平铺进 share/icons（v0.5.3 实测：bundle 内
# share/icons/ 只有 16x16/cursors/hicolor/*/index.theme，无 Adwaita 目录，
# 用户机 MSI 装后 GTK 找不到 Adwaita 主题 → 三个 symbolic 图标全部回退
# 缺失占位）。先 mkdir -p 父目录使 cp -r 语义确定（必得
# share/icons/Adwaita/），且复制失败即硬失败——「侧栏图标不可见」是
# 不可接受的静默降级。
mkdir -p "$OUT/share/icons"
[[ -d "$GTK4_BIN/../share/icons/Adwaita" ]] || {
  echo "GTK 运行时缺少 Adwaita 图标主题: $GTK4_BIN/../share/icons/Adwaita" >&2
  exit 1
}
cp -r "$GTK4_BIN/../share/icons/Adwaita" "$OUT/share/icons/"
# hicolor 是 GtkIconTheme 的 fallback 主题源，可选：缺失不阻断打包。
if [[ -d "$GTK4_BIN/../share/icons/hicolor" ]]; then
  cp -r "$GTK4_BIN/../share/icons/hicolor" "$OUT/share/icons/"
fi
# 产物自检：Adwaita 必须带 index.theme 且 symbolic 图标非空，否则侧栏图标
# 在用户机上必现缺失占位（宁可打包期失败，不放行带病产物）。
[[ -f "$OUT/share/icons/Adwaita/index.theme" ]] || {
  echo "产物自检失败: $OUT/share/icons/Adwaita/index.theme 不存在" >&2
  exit 1
}
if [[ -z $(find "$OUT/share/icons/Adwaita/symbolic" -name "*.svg" 2>/dev/null | head -1) ]]; then
  echo "产物自检失败: $OUT/share/icons/Adwaita/symbolic 无 SVG 图标" >&2
  exit 1
fi

# ---- license / 说明 ----
cp packaging/windows/LICENSE.txt "$OUT/"
cp packaging/windows/THIRD-PARTY.txt "$OUT/"
cp README.md "$OUT/README.txt"

# 一键修复入口（v0.16.28 修 ✗）：以前靠 release_one.sh 手工 cp → bundle 被清理脚本
# 重建后 bat 丢失、zip/MSI 里没有它 ✗ 用户拿不到自救入口 ✗。改为 bundle 自己负责 ✓
if [ -f .workbuddy/driver-fix-admin.bat ]; then
  cp .workbuddy/driver-fix-admin.bat "$OUT/" || { echo "[bat] 复制失败" >&2; exit 1; }
  echo "[bat] driver-fix-admin.bat 已随包"
else
  echo "[bat] 警告：.workbuddy/driver-fix-admin.bat 不存在，本包不含一键修复入口" >&2
fi

# ---- 汇总 ----
COUNT=$(find "$OUT" -type f | wc -l)
SIZE=$(du -sh "$OUT" | cut -f1)
echo "bundle 完成: $OUT（$COUNT 文件，$SIZE）"