#!/usr/bin/env bash
# gtk_bundle_closure.sh — 计算 hermitix-twin.exe 的 GTK 运行时 DLL 传递闭包。
#
# 用法：scripts/gtk_bundle_closure.sh <gtk-bin-dir> <exe> [out-file]
# 输出：每行一个 DLL 基名（仅非系统、需随包分发部分）。
#
# 思路：objdump -p 读导入表，递归展开；命中系统白名单/找不到即停。
# 白名单 = Windows 系统 DLL + VC 运行时分发 DLL（VCRedist/随包单带）。
set -euo pipefail

GTK_BIN=${1:?用法: gtk_bundle_closure.sh <gtk-bin-dir> <exe> [out-file]}
EXE=${2:?缺少 exe 路径}
OUT=${3:-/dev/stdout}

# Windows 系统 DLL（不进闭包；缺失时目标机必然不存在）
SYSTEM_DLLS=(
    advapi32 bcryptprimitives combase comctl32 comdlg32 cryptbase crypt32
    dbghelp d3d11 d3d12 dcomp dwmapi dwrite dxgi evr gdi32 hid imm32 iphlpapi
    kernel32 kernelbase mfplat mfreadwrite msimg32 msaatext msdmo msvcrt ntdll
    ole32 oleaut32 opengl32 powrprof propsys psapi rpcrt4 sechost setupapi
    shell32 shcore shlwapi user32 userenv usp10 uxtheme version winmm winspool
    ws2_32 dnsapi
    # UCRT/VC 运行时分发（随包单带或 VCRedist 提供）
    api-ms-win-core-synch-l1-2-0 api-ms-win-crt-heap-l1-1-0 api-ms-win-crt-locale-l1-1-0
    api-ms-win-crt-math-l1-1-0 api-ms-win-crt-runtime-l1-1-0 api-ms-win-crt-stdio-l1-1-0
    api-ms-win-crt-string-l1-1-0 api-ms-win-crt-time-l1-1-0
    api-ms-win-crt-convert-l1-1-0 api-ms-win-crt-environment-l1-1-0
    api-ms-win-crt-filesystem-l1-1-0 api-ms-win-crt-multibyte-l1-1-0
    api-ms-win-crt-process-l1-1-0 api-ms-win-crt-utility-l1-1-0 api-ms-win-crt-conio-l1-1-0
    api-ms-win-shcore-scaling-l1-1-1 winspool.drv ucrtbase
    vcruntime140 vcruntime140_1 msvcp140
)

is_system() {
    local dll=${1,,}
    dll=${dll%.dll}
    for s in "${SYSTEM_DLLS[@]}"; do
        [[ $dll == "$s" ]] && return 0
    done
    return 1
}

imports_of() { # <文件> → 打印导入的 DLL 名（小写）
    objdump -p "$1" 2>/dev/null | awk '/DLL Name/{print tolower($3)}'
}

declare -A seen=()
queue=("$EXE")
result=()

while ((${#queue[@]})); do
    cur=${queue[0]}; queue=("${queue[@]:1}")
    base=$(basename "$cur")
    [[ -n ${seen[$base]:-} ]] && continue
    seen[$base]=1
    while read -r dll; do
        [[ -z $dll ]] && continue
        is_system "$dll" && continue
        # 优先在 GTK bin 找，其次 exe 同目录（避免误收系统目录里的同名库）
        if [[ -f "$GTK_BIN/$dll" ]]; then
            result+=("$dll")
            queue+=("$GTK_BIN/$dll")
        elif [[ -f "$(dirname "$EXE")/$dll" ]]; then
            result+=("$dll")
            queue+=("$(dirname "$EXE")/$dll")
        else
            echo "警告: 未找到 $dll（由 $base 导入）" >&2
        fi
    done < <(imports_of "$cur")
done

# 去重排序输出
printf '%s\n' "${result[@]}" | sort -u > "$OUT"
echo "闭包共 $(wc -l < "$OUT") 个 DLL" >&2