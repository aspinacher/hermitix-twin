/*
 * Hermitix Twin — C ABI 开发期自检探针（M3-T01）。
 *
 * 目的：不依赖任何语言绑定，直接以 C 调用 UNIFFI C ABI，验证：
 *   1. 合同版本（ffi_hermitix_bindings_uniffi_contract_version == 29）
 *   2. 顶层字符串返回（core_version）：裸 UTF-8、无长度前缀
 *   3. 序列返回（list_hosts）：[i32 count][DeviceEntry...] 布局解析
 *   4. 错误返回（connect 非法 PIN / 不可达 Host）：错误缓冲
 *      [i32 variant][u16 code][string] 布局解析与码段正确性
 *   5. RustBuffer 分配/释放闭环（rustbuffer_alloc -> Rust free）
 *   6. connect 签名校验和哨兵（checksum_func_connect == HERMITIX_CHECKSUM_FUNC_CONNECT；
 *      参数个数类 ABI 漂移不改变合同版本，故单独校验，不匹配即早退）
 *
 * 编译（Windows / MinGW）：
 *   gcc -O1 -o cabi_probe.exe scripts/cabi_probe.c \
 *       -I platforms/harmony/napi -D PROBE_LIB="target/debug/hermitix_bindings.dll"
 * 编译（Linux / macOS）：
 *   gcc -O1 -o cabi_probe scripts/cabi_probe.c -I platforms/harmony/napi \
 *       -D PROBE_LIB='"target/debug/libhermitix_bindings.so"'
 *
 * 运行：./cabi_probe [--host 127.0.0.1:48010]（--host 仅演示 connect 错误面）
 */

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "hermitix_ffi.h"
#include "hermitix_ffi_abi.h"

#if defined(_WIN32)
#include <windows.h>
typedef HMODULE probe_lib_t;
static probe_lib_t probe_open(const char *path) { return LoadLibraryA(path); }
static void *probe_sym(probe_lib_t lib, const char *name) { return (void *)GetProcAddress(lib, name); }
#define PROBE_DL_CLOSE(lib) FreeLibrary(lib)
#else
#include <dlfcn.h>
typedef void *probe_lib_t;
static probe_lib_t probe_open(const char *path) { return dlopen(path, RTLD_NOW); }
static void *probe_sym(probe_lib_t lib, const char *name) { return dlsym(lib, name); }
#define PROBE_DL_CLOSE(lib) dlclose(lib)
#endif

#ifndef PROBE_LIB
#define PROBE_LIB "target/debug/libhermitix_bindings.so"
#endif

static int g_failures = 0;

#define CHECK(cond, ...)                                            \
    do {                                                            \
        if (cond) {                                                 \
            printf("  [PASS] " __VA_ARGS__);                       \
            printf("\n");                                           \
        } else {                                                    \
            printf("  [FAIL] " __VA_ARGS__);                       \
            printf("\n");                                           \
            g_failures++;                                           \
        }                                                           \
    } while (0)

/* RustBuffer 释放（错误路径也会留下缓冲）。 */
static void free_buffer(void (*rustbuffer_free)(hermitix_RustBuffer, hermitix_RustCallStatus *),
                        hermitix_RustBuffer buf) {
    hermitix_RustCallStatus st = {0, {0, 0, NULL}};
    if (buf.data) rustbuffer_free(buf, &st);
}

int main(int argc, char **argv) {
    const char *lib_path = PROBE_LIB;
    const char *closed = "127.0.0.1:49999"; /* 无人监听端口：必然握手超时。 */
    const char *host = "127.0.0.1:48110";   /* handshake_host 示例默认端口。 */
    const char *pin = "135790";
    for (int i = 1; i < argc; i++) {
        if (!strcmp(argv[i], "--host") && i + 1 < argc) host = argv[++i];
        if (!strcmp(argv[i], "--pin") && i + 1 < argc) pin = argv[++i];
    }

    printf("== Hermitix C ABI 自检（lib=%s）\n", lib_path);
    probe_lib_t lib = probe_open(lib_path);
    if (!lib) {
        fprintf(stderr, "无法加载库：%s\n", lib_path);
        return 2;
    }

    uint32_t (*contract_version)(void) =
        (uint32_t (*)(void))probe_sym(lib, "ffi_hermitix_bindings_uniffi_contract_version");
    hermitix_RustBuffer (*fn_core_version)(hermitix_RustCallStatus *) =
        (hermitix_RustBuffer (*)(hermitix_RustCallStatus *))probe_sym(
            lib, "uniffi_hermitix_bindings_fn_func_core_version");
    hermitix_RustBuffer (*fn_list_hosts)(uint64_t, hermitix_RustCallStatus *) =
        (hermitix_RustBuffer (*)(uint64_t, hermitix_RustCallStatus *))probe_sym(
            lib, "uniffi_hermitix_bindings_fn_func_list_hosts");
    /* connect 3 参 ABI（b1-1b 再生；权威 = bindings/swift/hermitixFFI.h 的 fn_func_connect）：
     * void* 返回 + (addr, pin, identity_dir, status)；identity_dir 空串 = Rust 侧回落默认身份目录。 */
    void *(*fn_connect)(hermitix_RustBuffer, hermitix_RustBuffer, hermitix_RustBuffer,
                        hermitix_RustCallStatus *) =
        (void *(*)(hermitix_RustBuffer, hermitix_RustBuffer, hermitix_RustBuffer,
                   hermitix_RustCallStatus *))probe_sym(
            lib, "uniffi_hermitix_bindings_fn_func_connect");
    hermitix_RustBuffer (*rustbuffer_alloc)(uint64_t, hermitix_RustCallStatus *) =
        (hermitix_RustBuffer (*)(uint64_t, hermitix_RustCallStatus *))probe_sym(
            lib, "ffi_hermitix_bindings_rustbuffer_alloc");
    void (*rustbuffer_free)(hermitix_RustBuffer, hermitix_RustCallStatus *) =
        (void (*)(hermitix_RustBuffer, hermitix_RustCallStatus *))probe_sym(
            lib, "ffi_hermitix_bindings_rustbuffer_free");

    if (!contract_version || !fn_core_version || !fn_list_hosts || !fn_connect ||
        !rustbuffer_alloc || !rustbuffer_free) {
        fprintf(stderr, "符号缺失：合同版本/函数/分配器 未全部导出\n");
        return 2;
    }

    /* connect 签名校验和哨兵（循 harmony napi 胶水层 Init 同款模式）：参数个数类 ABI 漂移
     *（如 connect 2 参 → 3 参）不改变合同版本，故在此单独校验；不匹配或缺符号时后续 connect
     * 调用即属 ABI 失配 UB，尽早失败退出。 */
    uint16_t (*fn_checksum_connect)(void) =
        (uint16_t (*)(void))probe_sym(lib, "uniffi_hermitix_bindings_checksum_func_connect");
    if (!fn_checksum_connect) {
        fprintf(stderr, "符号缺失：uniffi_hermitix_bindings_checksum_func_connect 未导出（旧版 connect 库？）\n");
        return 2;
    }
    uint16_t csum = fn_checksum_connect();
    if (csum != HERMITIX_CHECKSUM_FUNC_CONNECT) {
        fprintf(stderr, "connect 签名校验和不匹配：%u != %d（ABI 漂移，重编 libhermitix_bindings）\n",
                (unsigned)csum, HERMITIX_CHECKSUM_FUNC_CONNECT);
        return 2;
    }

    /* 1. 合同版本。 */
    printf("1) 合同版本\n");
    uint32_t cv = contract_version();
    CHECK(cv == HERMITIX_UNIFFI_CONTRACT_VERSION, "contract_version=%u（期望 %d）", cv,
          HERMITIX_UNIFFI_CONTRACT_VERSION);

    /* 2. 顶层字符串返回：core_version。 */
    printf("2) core_version（顶层裸串返回）\n");
    {
        hermitix_RustCallStatus st = {0, {0, 0, NULL}};
        hermitix_RustBuffer buf = fn_core_version(&st);
        int ok = (st.code == HERMITIX_CALL_SUCCESS);
        CHECK(ok, "调用成功（status=%d）", st.code);
        char version[64] = {0};
        int err = 0;
        hx_read_toplevel_string(&buf, version, sizeof version, &err);
        CHECK(ok && !err && strlen(version) > 0, "解析出版本串：\"%s\"（len=%llu）",
              err ? "<解析失败>" : version, (unsigned long long)buf.len);
        free_buffer(rustbuffer_free, buf);
    }

    /* 3. 序列返回：list_hosts（250ms 下限窗口）。 */
    printf("3) list_hosts（序列 + DeviceEntry 布局）\n");
    {
        hermitix_RustCallStatus st = {0, {0, 0, NULL}};
        hermitix_RustBuffer buf = fn_list_hosts(300, &st);
        int ok = (st.code == HERMITIX_CALL_SUCCESS);
        CHECK(ok, "调用成功（status=%d）", st.code);
        hx_device_list_t list;
        int err = 0;
        int pr = hx_parse_device_list(&buf, &list, &err);
        CHECK(ok && !err, "解析成功，设备数=%zu（缓冲 %llu 字节）", list.count,
              (unsigned long long)buf.len);
        for (size_t i = 0; ok && i < list.count; i++) {
            printf("       - id=%s name=%s addr=%s paired=%u\n", list.items[i].id,
                   list.items[i].name, list.items[i].addr, list.items[i].paired);
        }
        /* 空列表时缓冲应为 [00 00 00 00]（4 字节）或 0 长度。 */
        if (ok && !err) {
            CHECK(buf.len == 4 || buf.len == 0,
                  "缓冲大小符合序列布局（len=%llu，期望 4 或 0）",
                  (unsigned long long)buf.len);
        }
        (void)pr;
        free_buffer(rustbuffer_free, buf);
    }

    /* 4a. 错误返回：非法 PIN（InvalidArgument，SYS 域泛化槽 0xA00F）。 */
    printf("4a) connect 非法 PIN（错误缓冲：InvalidArgument）\n");
    {
        char errbuf[512];
        int err = 0;
        hermitix_RustBuffer addr_buf, pin_buf, id_buf;
        hx_string_to_buffer("127.0.0.1:48010", strlen("127.0.0.1:48010"), rustbuffer_alloc,
                            &addr_buf, &err);
        hx_string_to_buffer("12", 2, rustbuffer_alloc, &pin_buf, &err);
        hx_string_to_buffer("", 0, rustbuffer_alloc, &id_buf, &err);
        hermitix_RustCallStatus st = {0, {0, 0, NULL}};
        void *sess = fn_connect(addr_buf, pin_buf, id_buf, &st);
        CHECK(sess == NULL && st.code == HERMITIX_CALL_ERROR,
              "调用返回错误（status=%d, handle=%p）", st.code, sess);
        hx_ffi_error_t ferr;
        hx_parse_error(&st.error_buf, &ferr, &err);
        CHECK(ferr.variant == HERMITIX_ERR_INVALID_ARGUMENT, "变体=%d (%s)，期望 %d",
              ferr.variant, ferr.family, HERMITIX_ERR_INVALID_ARGUMENT);
        CHECK(ferr.code == HERMITIX_CODE_INVALID_ARGUMENT,
              "code=0x%04X，期望 0x%04X", ferr.code, HERMITIX_CODE_INVALID_ARGUMENT);
        snprintf(errbuf, sizeof errbuf, "message=\"%s\"", ferr.message);
        CHECK(strlen(ferr.message) > 0, "%s", errbuf);
        free_buffer(rustbuffer_free, st.error_buf);
    }

    /* 4b. 错误返回：不可达 Host（Network，0x8001）。 */
    printf("4b) connect 不可达 Host（错误缓冲：Network）\n");
    {
        char hostbuf[128];
        snprintf(hostbuf, sizeof hostbuf, "%s", closed);
        int err = 0;
        hermitix_RustBuffer addr_buf, pin_buf, id_buf;
        hx_string_to_buffer(hostbuf, strlen(hostbuf), rustbuffer_alloc, &addr_buf, &err);
        hx_string_to_buffer("", 0, rustbuffer_alloc, &pin_buf, &err);
        hx_string_to_buffer("", 0, rustbuffer_alloc, &id_buf, &err);
        hermitix_RustCallStatus st = {0, {0, 0, NULL}};
        void *sess = fn_connect(addr_buf, pin_buf, id_buf, &st);
        CHECK(sess == NULL && st.code == HERMITIX_CALL_ERROR,
              "调用返回错误（status=%d, handle=%p）", st.code, sess);
        hx_ffi_error_t ferr;
        hx_parse_error(&st.error_buf, &ferr, &err);
        CHECK(ferr.variant == HERMITIX_ERR_NETWORK, "变体=%d (%s)，期望 %d", ferr.variant,
              ferr.family, HERMITIX_ERR_NETWORK);
        CHECK(ferr.code == HERMITIX_CODE_NETWORK, "code=0x%04X，期望 0x%04X", ferr.code,
              HERMITIX_CODE_NETWORK);
        free_buffer(rustbuffer_free, st.error_buf);
    }

    /* 4c. connect 正常路径（--host 指向真实 Host 时验证 Session 方法）。 */
    printf("4c) connect 正常路径 + Session 方法（需真实 Host）\n");
    {
        const char *pin = "135790";
        for (int i = 1; i < argc; i++) {
            if (!strcmp(argv[i], "--pin") && i + 1 < argc) pin = argv[++i];
        }
        int err = 0;
        hermitix_RustBuffer addr_buf, pin_buf, id_buf;
        hx_string_to_buffer(host, strlen(host), rustbuffer_alloc, &addr_buf, &err);
        hx_string_to_buffer(pin, strlen(pin), rustbuffer_alloc, &pin_buf, &err);
        hx_string_to_buffer("", 0, rustbuffer_alloc, &id_buf, &err);
        hermitix_RustCallStatus st = {0, {0, 0, NULL}};
        void *sess = fn_connect(addr_buf, pin_buf, id_buf, &st);
        if (sess && st.code == HERMITIX_CALL_SUCCESS) {
            printf("  [PASS] connect(%s) 成功，handle=%p\n", host, sess);
            void (*fn_free_session)(void *) =
                (void (*)(void *))probe_sym(lib, "uniffi_hermitix_bindings_fn_free_session");
            void *(*fn_clone_session)(void *) =
                (void *(*)(void *))probe_sym(lib, "uniffi_hermitix_bindings_fn_clone_session");
            hermitix_RustBuffer (*fn_sid)(void *, hermitix_RustCallStatus *) =
                (hermitix_RustBuffer (*)(void *, hermitix_RustCallStatus *))probe_sym(
                    lib, "uniffi_hermitix_bindings_fn_method_session_session_id_hex");
            hermitix_RustBuffer (*fn_peer)(void *, hermitix_RustCallStatus *) =
                (hermitix_RustBuffer (*)(void *, hermitix_RustCallStatus *))probe_sym(
                    lib, "uniffi_hermitix_bindings_fn_method_session_peer_addr");
            uint64_t (*fn_epoch)(void *, hermitix_RustCallStatus *) =
                (uint64_t (*)(void *, hermitix_RustCallStatus *))probe_sym(
                    lib, "uniffi_hermitix_bindings_fn_method_session_epoch");
            if (!fn_sid || !fn_peer || !fn_epoch) {
                printf("  [FAIL] Session 方法符号缺失\n");
                g_failures++;
            } else {
                hermitix_RustCallStatus s1 = {0, {0, 0, NULL}};
                hermitix_RustBuffer sid = fn_sid(sess, &s1);
                char sid_hex[32] = {0};
                int e1 = 0;
                hx_read_toplevel_string(&sid, sid_hex, sizeof sid_hex, &e1);
                CHECK(!e1 && s1.code == HERMITIX_CALL_SUCCESS && strlen(sid_hex) == 8,
                      "session_id_hex=\"%s\"（8 位 hex）", e1 ? "<失败>" : sid_hex);
                free_buffer(rustbuffer_free, sid);

                hermitix_RustCallStatus s2 = {0, {0, 0, NULL}};
                hermitix_RustBuffer peer = fn_peer(sess, &s2);
                char peer_str[128] = {0};
                int e2 = 0;
                hx_read_toplevel_string(&peer, peer_str, sizeof peer_str, &e2);
                CHECK(!e2 && s2.code == HERMITIX_CALL_SUCCESS && strcmp(peer_str, host) == 0,
                      "peer_addr=\"%s\"（应等于 %s）", e2 ? "<失败>" : peer_str, host);
                free_buffer(rustbuffer_free, peer);

                hermitix_RustCallStatus s3 = {0, {0, 0, NULL}};
                uint64_t epoch = fn_epoch(sess, &s3);
                CHECK(s3.code == HERMITIX_CALL_SUCCESS && epoch == 1,
                      "epoch=%llu（应为 1）", (unsigned long long)epoch);
            }
            /* clone 语义演示：引用 +1 后归还一个，最后 free 原句柄。 */
            if (fn_clone_session && fn_free_session) {
                void *cloned = fn_clone_session(sess);
                fn_free_session(cloned);
                CHECK(cloned != NULL, "clone_session + free_session 闭环");
            }
            if (fn_free_session) fn_free_session(sess);
        } else {
            printf("  [SKIP] 无可用 Host（可先运行 crates/hermitix-bindings/examples/handshake_host.rs）\n");
            if (st.error_buf.data) free_buffer(rustbuffer_free, st.error_buf);
        }
    }

    PROBE_DL_CLOSE(lib);
    printf("\n== 自检结果：%s（失败 %d 项）\n", g_failures == 0 ? "全部通过" : "存在失败",
           g_failures);
    return g_failures == 0 ? 0 : 1;
}