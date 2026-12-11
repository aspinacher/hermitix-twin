#!/usr/bin/env bash
# gates.sh —— 三门禁一键跑 + 发布态体检（2026-12-12 增设 ✓）。
#
# 为什么单独成件 ✓：本会话多次靠 **target/ 下的临时脚本**跑门禁 ✗
# → 撞上「禁止临时脚本」红线 ✓（守卫当场逮到 ✗）→ 固化为正式脚本 ✓
#（规则 22 ✓ 正式件不是临时脚本 ✓ ✓）✓。
#
# 用法 ✓：scripts/gates.sh [--json]
#
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"

# 自备 PATH ✓（调用方可能没配 cargo/git ✓ —— 本项目在 MSYS2 bash 下跑 ✓）✓。
for d in "/d/SoftWare/Rust/cargo/bin" "/c/Users/aspinacher/.dotnet/tools" \
         "/d/SoftWare/Git/cmd" "/d/SoftWare/MSYS2/msys64/ucrt64/bin" "/c/Program Files/Git/cmd"; do
  [[ -d $d ]] && export PATH="$d:$PATH"
done
trim() { cut -d: -f1; }

echo "=== 1/4 cargo test ==="
cargo test --workspace --all-targets -- --test-threads=1 | tail -3
echo "=== 2/4 cargo clippy ==="
cargo clippy --workspace --all-targets -- -D warnings > /dev/null
echo "clippy: 0 warning"
echo "=== 3/4 cargo fmt ==="
cargo fmt --all -- --check
echo "fmt: exit 0"
echo "=== 4/4 发布态体检 ==="
bash scripts/release.sh status || true
echo "=== done ==="