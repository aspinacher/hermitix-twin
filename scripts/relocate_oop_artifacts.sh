#!/usr/bin/env bash
# 越界产物归位（幂等 · 先复制留档再删 · 自检）。
# 属主：hermitix-twin 会话。别的工作区的越界产物不由本脚本处理。
set -u
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ARCH="$ROOT/.localdata/out-of-workspace-archive"
LOG="$ROOT/.localdata/relocate.log"
mkdir -p "$ARCH" "$(dirname "$LOG")"; : > "$LOG"
say() { echo "$*" | tee -a "$LOG"; }

# ① 前置闸门：应用实例必须在停止态（identity.key 正被占用时复制/删都不安全）
if tasklist 2>/dev/null | grep -qi 'hermitix-twin'; then
  say "[abort] hermitix-twin 仍在运行——先退出再跑本脚本"; exit 1
fi
say "[gate] 无 hermitix-twin 进程，可继续"

# ② 归位清单：只归**本会话造成**的 D:\ht_* 调试目录
for d in D:/ht_show D:/ht_dbg D:/ht_dbg2 D:/ht_dbg3 D:/ht_dbg4 D:/ht_fix D:/ht_rot D:/ht_smoke D:/ht_smoke2 D:/ht_smoke3 D:/ht_smoke4 D:/ht_smoke5 D:/ht_dual D:/ht_ctrl D:/ht_pintest D:/ht_dual_test; do
  [ -d "$d" ] || continue
  name=$(basename "$d")
  stamp=$(date -r "$d" '+%Y%m%d-%H%M%S' 2>/dev/null || date '+%Y%m%d-%H%M%S')
  dest="$ARCH/$name-$stamp"
  # 复制留档（-a 保权限/时间戳；identity.key 的权限位也必须原样带走）
  cp -a "$d" "$dest" 2>>"$LOG" || { say "[fail] 复制失败：$d"; continue; }
  # 自检：复制件必须含同样的文件数（重点盯 identity.key）
  src_n=$(find "$d" -type f 2>/dev/null | wc -l)
  dst_n=$(find "$dest" -type f 2>/dev/null | wc -l)
  if [ "$src_n" != "$dst_n" ]; then say "[fail] 留档不完整：$d ($src_n != $dst_n)，不删原件"; continue; fi
  if [ -f "$d/identity.key" ] && [ ! -f "$dest/identity.key" ]; then say "[fail] identity.key 未留档，不删原件"; continue; fi
  # 留档完整才删原件（删除不可逆，所以前面必须复制成功）
  rm -rf "$d"
  say "[done] $d → $dest（$src_n 个文件），原件已删"
done

# ③ 验收：D:\ 下应无 ht_*
left=$(ls -d D:/ht_* 2>/dev/null | wc -l)
say "[verify] D:/ 下剩余 ht_* 目录：$left 个"
[ "$left" = "0" ] || say "[warn] 仍有残留，见 $LOG"
sz=$(du -sh "$ARCH" 2>/dev/null | awk '{print $1}')
say "[verify] 留档总量 $sz，位于 .localdata/out-of-workspace-archive/"
