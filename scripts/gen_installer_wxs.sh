#!/usr/bin/env bash
# gen_installer_wxs.sh — 由 bundle 生成 WiX 安装脚本（packaging/windows/hermitix.wxs）。
#
# 产物特性：
#   - WixUI_InstallDir：安装时显示“目标文件夹”对话框（可浏览选择安装位置）；
#   - 开始菜单 + 桌面快捷方式；ARP 卸载入口（添加/删除程序）；
#   - 每个文件独立 Component（显式 GUID，保证升级幂等；UpgradeCode 固定存证）；
#   - app-local VC/GTK 运行时，用户机无需预装 VCRedist/GTK。
#
# 用法：scripts/gen_installer_wxs.sh [bundle-dir] [out-wxs]
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"
BUNDLE=${1:-$(ls -d dist/hermitix-twin-*-win64 | head -1)}
OUT=${2:-packaging/windows/hermitix.wxs}
TMP_OUT="${OUT}.tmp"
trap 'rm -f "$TMP_OUT"' EXIT
shopt -s nullglob  # 2026-12-18：emit_dirs 零 fork glob（见函数注释）
# 2026-12-18 修：$RANDOM 弱种子 → 同运行内序列相同 → 两组件 GUID 撞车（WIX0369，r11 实测三次同撞）→ 强种子 = 纳秒时间戳 ⊕ PID。
RANDOM=$(( ( $(date +%s%N) + $$ * 2654435761 ) & 0x7FFF ))
VERSION=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')
[[ -d $BUNDLE ]] || { echo "bundle 不存在: $BUNDLE（先跑 scripts/make_windows_bundle.sh）" >&2; exit 1; }

# GUID 池（2026-12-18 修 ✗→✓）：$RANDOM 序列在单次运行内自撞（r11/r12 连续两轮 WIX0369 重复 GUID 实测）
# → 改 /dev/urandom 一次性预生成：48000B = 3000 个 GUID，new_guid 零 fork 从池取，性能等同旧内建版。
GUID_POOL=()
# 2026-12-18 手术优化：new_guid/san_id/dir_id 全改全局变量赋值（零 fork）——旧版逐组件 $(...) 命令替换 fork（合计 ~5000 次）在
# 内存压力下 MSYS2 fork child_copy 间歇失败（v0.17.2 实测三连挂）；全局版父 shell 直接更新，无子 shell/状态文件。
GUID_IDX=0
NEW_GUID_RESULT=""
trap 'rm -f "$TMP_OUT"' EXIT
_hexall=$(openssl rand -hex 48000) # 熵源 /dev/urandom 管道→openssl 单 fork（2026-12-18 修：MSYS2 管道间歇挂起 v0.17.2 实测卡 10min；输出等价 96000 hex=3000 GUID）
_hexall=${_hexall^^}
for ((gi = 0; gi + 32 <= ${#_hexall}; gi += 32)); do
    h=${_hexall:gi:32}
    GUID_POOL+=("${h:0:8}-${h:8:4}-${h:12:4}-${h:16:4}-${h:20:12}")
done
new_guid() { # 零 fork：GUID_IDX 取池 + 父 shell 递增；结果在 NEW_GUID_RESULT
    if ((GUID_IDX >= ${#GUID_POOL[@]})); then
        echo "GUID 池耗尽（${#GUID_POOL[@]} 个不够）——检查 bundle 文件数" >&2
        exit 1
    fi
    NEW_GUID_RESULT=${GUID_POOL[GUID_IDX]}
    GUID_IDX=$((GUID_IDX + 1))
}

# UpgradeCode：固定存证（保证同一产品的升级链稳定）
UPGRADE_FILE=packaging/windows/upgrade_code.txt
if [[ -f $UPGRADE_FILE ]]; then
    UPGRADE_CODE=$(awk '{print $2}' "$UPGRADE_FILE")
else
    UPGRADE_CODE=$(new_guid)
    echo "UPGRADE_CODE $UPGRADE_CODE" > "$UPGRADE_FILE"
fi

# ---- License RTF（WixUI 许可页只吃 RTF；LICENSE.txt 为纯 ASCII，直包即可）----
RTF=packaging/windows/LICENSE.rtf
{
    printf '{\\\\rtf1\\\\ansi\\\\deff0{\\\\fonttbl{\\\\f0\\\\fnil\\\\fcharset0 Segoe UI;}}\\\\f0\\\\fs18 '
    awk '{
        gsub(/[\\{}]/,"\\\\&&");
        if (NF==0) printf "\\\\par ";
        else printf "%s\\\\par ", $0;
    }' packaging/windows/LICENSE.txt
    printf '}\n'
} > "$RTF"

# ---- 工具函数 ----
DIR_ID_RESULT=""
dir_id() { # <相对目录（无 ./ 前缀）> → 稳定 WiX 目录 Id（零 fork：结果在 DIR_ID_RESULT）
    case "$1" in
        "") DIR_ID_RESULT="INSTALLFOLDER";;
        "share") DIR_ID_RESULT="SHARE_DIR";;
        "share/glib-2.0") DIR_ID_RESULT="GLIB_DIR";;
        "share/glib-2.0/schemas") DIR_ID_RESULT="GLIB_SCHEMAS_DIR";;
        "lib") DIR_ID_RESULT="LIB_DIR";;
        "lib/gdk-pixbuf-2.0") DIR_ID_RESULT="PIXBUF_DIR";;
        "lib/gdk-pixbuf-2.0/2.10.0") DIR_ID_RESULT="PIXBUF_VER_DIR";;
        "lib/gdk-pixbuf-2.0/2.10.0/loaders") DIR_ID_RESULT="PIXBUF_LOADERS_DIR";;
        *) local up="${1^^}"; DIR_ID_RESULT="DIR_${up//[^A-Z0-9]/_}";;
    esac
}
# san_id：零 fork（2026-12-18 再修：旧版 $(san_id) 命令替换仍逐文件 fork 2 次 ≈1820——改全局变量赋值）。
SAN_ID_RESULT=""
san_id() { local up="${1^^}"; SAN_ID_RESULT="${up//[^A-Z0-9]/_}"; }

# 递归发射目录树（在 bundle 内按 depth-first）
emit_dirs() {
    # 2026-12-18 手术优化：find|sed|sort 管道 → bash glob（nullglob 已全局设；展开序=字典序=与 sort 等价）——零 fork；
    # 旧版每层目录 3 fork+子 shell，递归深度×目录数 fork 风暴在内存压力下间歇挂起（v0.17.2 实测挂点=此处）。
    local rel=$1 sub name id
    for sub in "$BUNDLE/$rel"/*/; do
        [[ -d $sub ]] || continue
        sub=${sub#"$BUNDLE/"}
        sub=${sub#./}
        sub=${sub%/}
        name="${sub##*/}"
        dir_id "$sub"; id=$DIR_ID_RESULT
        echo "          <Directory Id=\"$id\" Name=\"$name\">"
        emit_dirs "$sub"
        echo "          </Directory>"
    done
}

# ---- 生成 ----
{
    echo "<?xml version=\"1.0\" encoding=\"UTF-8\"?>"
    echo "<!-- 由 scripts/gen_installer_wxs.sh 自动生成，请勿手改（bundle: $BUNDLE） -->"
    echo "<Wix xmlns=\"http://wixtoolset.org/schemas/v4/wxs\""
    echo "     xmlns:ui=\"http://wixtoolset.org/schemas/v4/wxs/ui\">"
    # Codepage="65001"（UTF-8）：Manufacturer 含中文，默认 1252 代码页会报 WIX0311
    # 并丢字符串（v0.2.8 实测：中文厂牌在 1252 下编译失败、产物损坏）。
    echo "  <Package Name=\"Hermitix Twin\" Language=\"1033\" Version=\"$VERSION.0\""
    echo "           Manufacturer=\"aspinacher (一颗菠菜)\" UpgradeCode=\"{$UPGRADE_CODE}\""
    echo "           Codepage=\"65001\" InstallerVersion=\"500\" Scope=\"perUser\">"
    echo "    <SummaryInformation Description=\"Hermitix Twin Desktop streaming (Host/Client, single port 48010)\" />"
    echo "    <MajorUpgrade DowngradeErrorMessage=\"A newer version of Hermitix Twin is installed. Please uninstall it first.\" />"
    echo "    <Property Id=\"WIXUI_INSTALLDIR\" Value=\"INSTALLFOLDER\" />"
    # 用户裁决（2026-12-03）：部署后不允许有任何文件输出到 C 盘。INSTALLFOLDER
    # 默认值由同名 Property 指定（MSI 标准机制：属性名与目录 Id 相同即覆盖目录
    # 默认路径，WIXUI_InstallDir 浏览框同此通道）——默认 D:\Hermitix Twin（本机
    # 数据盘），安装对话框仍可浏览改选；MSI_DEFAULT_DIR 环境变量可覆盖该默认值。
    # 运行时数据（config/trust/identity/logs/backup/tmp）由 hermitix_core::paths
    # 总闸落在 exe 同目录，安装到 D: 即全链零 C 盘输出。
    echo "    <Property Id=\"INSTALLFOLDER\" Value=\"${MSI_DEFAULT_DIR:-D:\\Hermitix Twin}\" />"
    echo "    <Property Id=\"ARPHELPLINK\" Value=\"https://github.com/hermitix-twin/hermitix-twin\" />"
    echo "    <WixVariable Id=\"WixUILicenseRtf\" Value=\"$RTF\" />"
    echo "    <ui:WixUI Id=\"WixUI_InstallDir\" />"
    echo "    <MediaTemplate EmbedCab=\"yes\" CompressionLevel=\"high\" />"
    echo "    <Feature Id=\"Main\" Title=\"Hermitix Twin\" Level=\"1\" AllowAbsent=\"no\">"
    echo "      <ComponentGroupRef Id=\"AppFiles\" />"
    echo "      <ComponentRef Id=\"StartMenuShortcut\" />"
    echo "      <ComponentRef Id=\"DesktopShortcut\" />"
    echo "    </Feature>"
    echo "  </Package>"
    echo ""
    echo "  <Fragment>"
    # 目录树仍挂 LocalAppDataFolder（Directory 表解析路径），但 INSTALLFOLDER
    # 的最终路径由 Package 内同名 Property 覆盖（默认 D:\Hermitix Twin）——
    # 安装时以浏览框所见为准，不再落 C 盘。
    echo "    <!-- 目录树（默认见上方 INSTALLFOLDER Property：D:\\Hermitix Twin）-->"
    echo "    <StandardDirectory Id=\"LocalAppDataFolder\">"
    echo "      <Directory Id=\"PROGRAMS_DIR\" Name=\"Programs\">"
    echo "        <Directory Id=\"INSTALLFOLDER\" Name=\"Hermitix Twin\">"
    emit_dirs "."
    echo "        </Directory>"
    echo "      </Directory>"
    echo "    </StandardDirectory>"
    echo "    <StandardDirectory Id=\"ProgramMenuFolder\">"
    echo "      <Directory Id=\"ProgramMenuDir\" Name=\"Hermitix Twin\" />"
    echo "    </StandardDirectory>"
    echo "    <StandardDirectory Id=\"DesktopFolder\" />"
    echo ""
    echo "    <!-- 应用文件（每文件独立 Component + 显式 GUID）-->"
    echo "    <ComponentGroup Id=\"AppFiles\">"
    idx=0
    EXE_FILE_ID=""
    while IFS= read -r f; do
        rel=${f#./}
        # 2026-12-18 手术优化：dirname/basename/dir_id/san_id/new_guid 全零 fork（参数展开+全局变量）——旧版逐文件 ~5-6 fork × 910 ≈ 5000。
        if [[ $rel == */* ]]; then d="${rel%/*}"; else d="."; fi
        [[ $d == "." ]] && d=""
        base="${rel##*/}"
        dir_id "$d"; did=$DIR_ID_RESULT
        san_id "$rel"; cid="C${SAN_ID_RESULT}$idx"
        fid="F${SAN_ID_RESULT}"
        [[ $rel == "hermitix-twin.exe" ]] && EXE_FILE_ID=$fid
        new_guid
        echo "        <Component Id=\"$cid\" Guid=\"{$NEW_GUID_RESULT}\" Directory=\"$did\">"
        echo "          <File Id=\"$fid\" Source=\"$BUNDLE/$rel\" KeyPath=\"yes\" />"
        echo "        </Component>"
        idx=$((idx + 1))
    done < <(cd "$BUNDLE" && find . -type f | sort)
    echo "    </ComponentGroup>"
    echo ""
    echo "    <!-- 开始菜单快捷方式 -->"
    new_guid
    echo "    <Component Id=\"StartMenuShortcut\" Guid=\"{$NEW_GUID_RESULT}\" Directory=\"ProgramMenuDir\">"
    echo "      <Shortcut Id=\"StartMenuLnk\" Name=\"Hermitix Twin\" Description=\"Desktop streaming Host/Client\" Target=\"[#$EXE_FILE_ID]\" WorkingDirectory=\"INSTALLFOLDER\" />"
    echo "      <RemoveFolder Id=\"ProgramMenuDir\" On=\"uninstall\" />"
    echo "      <RegistryValue Root=\"HKCU\" Key=\"Software\\Hermitix Twin\\Installed\" Name=\"startmenu\" Type=\"integer\" Value=\"1\" KeyPath=\"yes\" />"
    echo "    </Component>"
    echo ""
    echo "    <!-- 桌面快捷方式（卸载随组件自动清除）-->"
    new_guid
    echo "    <Component Id=\"DesktopShortcut\" Guid=\"{$NEW_GUID_RESULT}\" Directory=\"DesktopFolder\">"
    echo "      <Shortcut Id=\"DesktopLnk\" Name=\"Hermitix Twin\" Description=\"Desktop streaming Host/Client\" Target=\"[#$EXE_FILE_ID]\" WorkingDirectory=\"INSTALLFOLDER\" />"
    echo "      <RegistryValue Root=\"HKCU\" Key=\"Software\\Hermitix Twin\\Installed\" Name=\"desktop\" Type=\"integer\" Value=\"1\" KeyPath=\"yes\" />"
    echo "    </Component>"
    echo "  </Fragment>"
    echo "</Wix>"
} > "$TMP_OUT"

# 完整生成后再原子替换，避免中断留下截断的 WXS。
mv -f "$TMP_OUT" "$OUT"
trap - EXIT

echo "生成 $OUT"
echo "  版本 $VERSION.0 / UpgradeCode {$UPGRADE_CODE} / $(grep -c '<Component ' "$OUT") 个 Component"
