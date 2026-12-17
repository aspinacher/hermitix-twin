#!/usr/bin/env bash
# Hermitix Twin — macOS Swift 壳一键构建/运行（P8）。【在 macOS 上运行】
#
# 流程：① cargo 构建 hermitix-bindings dylib（宿主默认 target）
#       ② 同步 bindings/swift/ 生成物到包内（保证与 gen-bindings.sh 产物一致）
#       ③ dylib 复制到包内 Libs/（Package.swift 以 -L<绝对路径> 链接并写 rpath）
#       ④ swift run HermitixShell 起窗口。
#
# 前置：Rust stable（cargo）+ Xcode Command Line Tools（swift）。
# 说明：本壳为盲写（开发机无 Swift 工具链），未经编译/实测；预期首编有错，
#       把错误清单发回主会话迭代（platforms/macos/README.md 首编检查清单）。
# 架构备注：arm64/x86_64 通用二进制可加 --target 双编 + lipo 合并，v1 从简。

set -euo pipefail

cd "$(dirname "$0")/.."
REPO="$PWD"
PKG="$REPO/platforms/macos"

# 工具链自检（缺失时给出可执行的修复指引）。
if ! command -v cargo >/dev/null 2>&1; then
  echo "错误：未找到 cargo。请安装 Rust stable（rustup.rs）后重试。" >&2
  exit 1
fi
if ! command -v swift >/dev/null 2>&1; then
  echo "错误：未找到 swift。请安装 Xcode Command Line Tools：xcode-select --install" >&2
  exit 1
fi

PROFILE="debug"
if [ "${1:-}" = "--release" ]; then
  PROFILE="release"
  echo "==> 使用 release profile"
fi

echo "==> [1/4] cargo build -p hermitix-bindings（$PROFILE）"
# 默认宿主 target（Apple Silicon → arm64-apple-darwin；Intel → x86_64-apple-darwin）。
if [ "$PROFILE" = "release" ]; then
  cargo build -p hermitix-bindings --release
else
  cargo build -p hermitix-bindings
fi

DYLIB="$REPO/target/$PROFILE/libhermitix_bindings.dylib"
if [ ! -f "$DYLIB" ]; then
  echo "错误：未找到 $DYLIB" >&2
  echo "请先在仓库根执行 scripts/gen-bindings.sh 生成绑定与 dylib（或检查 cargo 输出）。" >&2
  exit 1
fi

echo "==> [2/4] 同步 Swift 绑定（bindings/swift → 包内，与 gen-bindings.sh 产物一致）"
# 真相源 = 仓库根 bindings/swift/（gen-bindings.sh 生成物，已入库）；
# 若 hermitix.udl 有改动，请先跑 scripts/gen-bindings.sh 再跑本脚本，
# 否则运行期会报 UniFFI contract/API checksum mismatch（README 检查清单第 5 条）。
for f in hermitix.swift hermitixFFI.h hermitixFFI.modulemap; do
  if [ ! -f "$REPO/bindings/swift/$f" ]; then
    echo "错误：缺少 bindings/swift/$f，请先执行 scripts/gen-bindings.sh" >&2
    exit 1
  fi
done
mkdir -p "$PKG/Sources/hermitixFFI/include" "$PKG/Sources/HermitixShell" "$PKG/Libs"
cp "$REPO/bindings/swift/hermitix.swift" "$PKG/Sources/HermitixShell/hermitix.swift"
cp "$REPO/bindings/swift/hermitixFFI.h" "$PKG/Sources/hermitixFFI/include/hermitixFFI.h"
# modulemap 在 SwiftPM 里必须叫 module.modulemap（内容中的模块名 hermitixFFI 不变）。
# 二审 B4：剥离 use "_Builtin_stdbool/_Builtin_stdint"——Xcode 26/27 clang 默认
# -fbuiltin-headers-in-system-modules、独立 _Builtin_* 模块不复存在 → canImport 击穿 →
# 数百条级联错误（uniffi upstream issue #2917、0.33 未修）。剥离对 Xcode 16 亦安全
# （头文件自带 #include <stdint.h>）。效果需真机首编验证（README 修订记录含备选方案 B）。
grep -v '_Builtin_' "$REPO/bindings/swift/hermitixFFI.modulemap" > "$PKG/Sources/hermitixFFI/include/module.modulemap"

echo "==> [3/4] 复制 dylib 到包内 Libs/（Package.swift -L + rpath 指向该目录）"
cp "$DYLIB" "$PKG/Libs/libhermitix_bindings.dylib"

echo "==> [4/4] swift run HermitixShell"
cd "$PKG"
# rpath 已写入可执行文件（绝对路径指向 Libs/），正常无需 DYLD_LIBRARY_PATH；
# 下面 export 仅作手动 swift build/run 的兜底（指向 cargo 产物目录）。
export DYLD_LIBRARY_PATH="$REPO/target/$PROFILE${DYLD_LIBRARY_PATH:+:$DYLD_LIBRARY_PATH}"
swift run HermitixShell
