# Hermitix Twin — 鸿蒙 NAPI 原生模块构建（M3-T01）。
#
# 在 DevEco Studio 工程中的使用方式：
#   1. 把本目录（napi/）拷入 entry/src/main/cpp/；
#   2. 把 cargo 产出的 OHOS 静态库放进
#      entry/libs/arm64-v8a/libhermitix_bindings.a
#      （构建：rustup target add aarch64-unknown-linux-ohos &&
#        cargo build -p hermitix-bindings --release --target aarch64-unknown-linux-ohos
#        产物在 target/aarch64-unknown-linux-ohos/release/libhermitix_bindings.a，
#        或使用 ohos-rs / ohpkg 等社区工具链脚本化）；
#   3. entry/build-profile.json5 的 buildOption.externalNativeOptions.path
#      指向本 CMakeLists.txt；
#   4. ArkTS 侧 `import hermitix from 'libhermitix_napi.so'`（见
#      platforms/harmony/examples/hermitix_client_demo.ets）。
#
# 链接语义：静态库内含 uniffi C ABI 符号（uniffi_hermitix_bindings_fn_func_*），
# 由本胶水层唯一引用；不许有两处链接同一符号（重复初始化 panic）。

cmake_minimum_required(VERSION 3.5.0)
project(hermitix_napi)

set(NATIVERENDER_ROOT_PATH ${CMAKE_CURRENT_SOURCE_DIR})

include_directories(
    ${NATIVERENDER_ROOT_PATH}
    # OHOS NDK 的 sysroot 已由 DevEco 工具链注入 napi/native_api.h；
    # 纯命令行构建时可显式追加：${OHOS_NDK}/sysroot/usr/include
)

# Rust 侧静态库（按 ABI 目录查找；DevEco 只编 arm64 起步）。
set(HERMITIX_LIB_DIR "${NATIVERENDER_ROOT_PATH}/../../../libs/${OHOS_ARCH}")
find_library(HERMITIX_BINDINGS_LIB
    NAMES hermitix_bindings
    PATHS ${HERMITIX_LIB_DIR}
    NO_DEFAULT_PATH)

add_library(hermitix_napi SHARED hermitix_napi.cpp)

target_link_libraries(hermitix_napi PUBLIC
    ${HERMITIX_BINDINGS_LIB}
    libace_napi.z.so
    libhilog_ndk.z.so)

# C++17：胶水层用了 std::string 与结构化初始化。
target_compile_options(hermitix_napi PRIVATE -std=c++17 -fPIC)
