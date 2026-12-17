#!/usr/bin/env bash
# Hermitix Twin 多语言绑定生成脚本（M3-T01）。
#
# 用法：
#   scripts/gen-bindings.sh            # debug 构建 + 生成 Kotlin/Swift 绑定
#   scripts/gen-bindings.sh --release  # release 构建 + 生成
#
# 输出：
#   bindings/kotlin/   Kotlin（Android 壳）绑定 + 使用示例
#   bindings/swift/    Swift（iOS/iPadOS 壳）绑定 + 使用示例
#   target/{debug,release}/libhermitix_bindings.{so,dylib,dll}  原生库产物
#
# 鸿蒙（ArkTS）不适用 UniFFI 生成器：见 platforms/harmony/napi/ 的 NAPI 胶水层，
# 直接调 UNIFFI C ABI 符号（uniffi_hermitix_bindings_fn_func_* 等）。
#
# 依赖：Rust stable + uniffi-bindgen（workspace 内置 hermitix-bindgen，无需全局安装）。
# Kotlin/Swift 格式化工具（ktlint/swiftformat）不在 CI 基线内，默认 --no-format；
# 本机装有格式化工具时可去掉 --no-format。

set -euo pipefail

cd "$(dirname "$0")/.."

PROFILE="debug"
if [ "${1:-}" = "--release" ]; then
    PROFILE="release"
    echo "==> 使用 release profile"
fi

UDL="crates/hermitix-bindings/src/hermitix.udl"

echo "==> [1/3] 构建 hermitix-bindings（$PROFILE）"
if [ "$PROFILE" = "release" ]; then
    cargo build -p hermitix-bindings --release
else
    cargo build -p hermitix-bindings
fi

echo "==> [2/3] 生成 Kotlin 绑定 -> bindings/kotlin"
cargo run -q -p hermitix-bindgen -- generate "$UDL" \
    --language kotlin \
    --out-dir bindings/kotlin \
    --no-format

echo "==> [3/3] 生成 Swift 绑定 -> bindings/swift"
cargo run -q -p hermitix-bindgen -- generate "$UDL" \
    --language swift \
    --out-dir bindings/swift \
    --no-format

echo
echo "完成。产物："
echo "  - Kotlin: bindings/kotlin/hermitix.kt（含 DeviceEntry/Session/HermitixFfiError 类型）"
echo "  - Swift:  bindings/swift/hermitix.swift"
echo "  - 原生库: target/$PROFILE/libhermitix_bindings.*（cdylib/staticlib）"
echo
echo "下一步（平台壳接线）："
echo "  Android:  把 bindings/kotlin 加入 Gradle sources；nativeLibrary 指向 libhermitix_bindings.so"
echo "  iOS:      bindings/swift 加入 Xcode target；链接 libhermitix_bindings.a 或 .dylib"
echo "  鸿蒙:     按 platforms/harmony/napi/README.md 用 OHOS NDK 构建 NAPI 模块"