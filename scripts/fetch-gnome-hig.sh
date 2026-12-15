#!/usr/bin/env bash
# 抓 GTK4/libadwaita 官方样式定义，用于配色对齐（网络不通时如实退出，不假装成功）。
# 用法：bash scripts/fetch-gnome-hig.sh [out-dir]
# 输出：<out-dir>/gtk-adwaita-colors.scss 等原文 + FETCH-STATUS.txt（成功/失败的证据）
# 默认 out-dir=.localdata/hig-ref（工作区内，禁写工作区外）
set -uo pipefail

# 自备 PATH（与 build_msi.sh / release.sh 同因）：MSYS2 直接跑 bash.exe 时
# 缺 coreutils，dirname/mkdir/tee/date/ls 全部 command not found。
export PATH="${MSYS2_USR:-/usr/bin}:${MSYS2_UCRT:-/ucrt64/bin}:/d/SoftWare/MSYS2/msys64/usr/bin:/d/SoftWare/Git/cmd:$PATH"
cd "$(dirname "$0")/.."
ROOT=$(pwd)
OUT=${1:-$ROOT/.localdata/hig-ref}
mkdir -p "$OUT"
STATUS="$OUT/FETCH-STATUS.txt"
: > "$STATUS"
ok=0; fail=0

grab() {
    local url=$1 file=$2 note=$3 sz
    if curl -fsSL --connect-timeout 8 --max-time 30 -o "$OUT/$file" "$url" 2>/dev/null; then
        sz=$(stat -c%s "$OUT/$file" 2>/dev/null || echo 0)
        if [ "$sz" -gt 200 ]; then
            echo "OK  $file  ${sz}B  <- $note  $url" | tee -a "$STATUS"
            ok=$((ok+1))
        else
            echo "FAIL(体太小 ${sz}B, 疑似 HTML 错误页)  $note  $url" | tee -a "$STATUS"
            rm -f "$OUT/$file"
            fail=$((fail+1))
        fi
    else
        echo "FAIL(连接失败)  $note  $url" | tee -a "$STATUS"
        rm -f "$OUT/$file"
        fail=$((fail+1))
    fi
}

echo "== $(date '+%F %T') 抓 GTK4/libadwaita 官方样式定义 ==" | tee -a "$STATUS"

# 语义色变量定义（GTK4 的 Adwaita 主题）
grab "https://raw.githubusercontent.com/GNOME/gtk/main/gtk/theme/Adwaita/_colors.scss" \
     "gtk-adwaita-colors.scss" "GTK4 Adwaita 语义色定义"

# libadwaita 的样式变量（accent/success/warning/error 等）
grab "https://raw.githubusercontent.com/GNOME/libadwaita/main/src/stylesheet/_variables.scss" \
     "libadwaita-variables.scss" "libadwaita 语义变量"

# 公共配色片段（控件状态：hover/active/disabled 的处理方式）
grab "https://raw.githubusercontent.com/GNOME/gtk/main/gtk/theme/Adwaita/_common.scss" \
     "gtk-adwaita-common.scss" "Adwaita 公共样式"

echo "" | tee -a "$STATUS"
echo "== 汇总：成功 $ok / 失败 $fail ==" | tee -a "$STATUS"
if [ "$fail" -gt 0 ]; then
    echo "提示：有失败项说明网络仍不通；不要基于失败抓取做任何配色结论。" | tee -a "$STATUS"
fi
ls -la "$OUT" | sed 's/^/  /'

