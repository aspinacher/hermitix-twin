#!/usr/bin/env bash
# 工作区磁盘清理（幂等 · 可复跑 · 自检 · 日志）。发版只用 release，debug 缓存是纯负担。
# 规则 14-b：重复动作固化为脚本；发现自己在做第 2 遍就停手写脚本。
set -u
ROOT="${1:-/d/WorkSpace/hermitix-twin}"
LOG="$ROOT/.workbuddy/cleanup.log"
TS() { date '+%Y-%m-%d %H:%M:%S'; }

GiB() { # $1 = 字节 -> GiB 字符串
  awk -v b="$1" 'BEGIN{printf "%.2f GiB", b/1073741824}'
}

size_of() { # $1 = 路径；不存在回 0
  if [ -e "$1" ]; then du -sb "$1" 2>/dev/null | awk '{print $1}'; else echo 0; fi
}

rm_dir() { # $1 = 相对/绝对路径；$2 = 说明
  local p="$1"
  [ -d "$p" ] || { echo "[skip] $2：不存在 $p" | tee -a "$LOG" >/dev/null; return 0; }
  local before after freed
  before=$(size_of "$p")
  rm -rf "$p"
  after=$(size_of "$p")
  freed=$((before - after))
  echo "[clean] $2 → 释放 $(GiB $freed)（残留 $(GiB $after)）" | tee -a "$LOG" >/dev/null
}

mkdir -p "$(dirname "$LOG")"
: > "$LOG"
echo "[$(TS)] 工作区清理开始 root=$ROOT" >> "$LOG"
TOTAL_BEFORE=0
for p in "$ROOT/target" "$ROOT/dist" "$ROOT/.workbuddy" "$ROOT/.driver"; do
  TOTAL_BEFORE=$((TOTAL_BEFORE + $(size_of "$p")))
done

# ① debug 构建缓存：发版只用 release，debug 从未用于发布 → 全删（重建代价仅时间）
rm_dir "$ROOT/target/debug"    "debug 构建缓存（build+incremental+deps）"
# ② 测试/临时残留
rm_dir "$ROOT/target/release/tmp" "release 临时文件"
rm_dir "$ROOT/target/debug/tmp"    "debug 临时文件"
# ③ 旧制版：按**制品类型分别**取最新一套（zip 与 msi 各自比，不能混比 ✗）
#    旧实现用 zip 的最新当唯一基准 → msi 全被判非最新而误删 ✗（0.16.27 的 msi 被删过 ✗）。
if [ -d "$ROOT/dist" ]; then
  kept=0; removed=0
  for pat in 'hermitix-twin-v*-win64-portable.zip' 'hermitix-twin-v*-x64.msi'; do
    latest=$(ls -t "$ROOT"/dist/$pat 2>/dev/null | head -1)
    for f in "$ROOT"/dist/$pat; do
      [ -e "$f" ] || continue
      if [ -n "$latest" ] && [ "$f" != "$latest" ]; then
        s=$(stat -c%s "$f"); rm -f "$f"; removed=$((removed + s)); echo "[clean] 旧制品 $(basename "$f")" >> "$LOG"
      else kept=$((kept + $(stat -c%s "$f" 2>/dev/null || echo 0))); fi
    done
  done
  echo "[dist] 保留 $(GiB $kept)，清理 $(GiB $removed)" | tee -a "$LOG" >/dev/null
fi
TOTAL_AFTER=0
for p in "$ROOT/target" "$ROOT/dist" "$ROOT/.workbuddy" "$ROOT/.driver"; do
  TOTAL_AFTER=$((TOTAL_AFTER + $(size_of "$p")))
done
FREED=$((TOTAL_BEFORE - TOTAL_AFTER))
echo "[$(TS)] 清理完成：$(size_of "$ROOT/target") target / $(size_of "$ROOT/dist") dist" >> "$LOG"
echo "[$(TS)] 释放合计 $(GiB $FREED)（before $(GiB $TOTAL_BEFORE) → after $(GiB $TOTAL_AFTER)）" >> "$LOG"

# 自检：release 可执行文件必须仍在（发版依赖它）
if [ -f "$ROOT/target/release/hermitix-twin.exe" ]; then
  echo "[selfcheck] release/hermitix-twin.exe 在位 ✓" | tee -a "$LOG" >/dev/null
else
  echo "[selfcheck] !! release/hermitix-twin.exe 缺失（下次构建会重建，约 10s）" | tee -a "$LOG" >/dev/null
fi
echo "[$(TS)] 自检完成" >> "$LOG"
echo "[$(TS)] 工作区清理结束" >> "$LOG"
cat "$LOG"
