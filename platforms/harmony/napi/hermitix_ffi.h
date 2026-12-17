/*
 * Hermitix Twin — UNIFFI C ABI 声明（M3-T01，v0.29.5 生成面对齐）。
 *
 * 本文件按 uniffi 0.29.5 的 C ABI 手写声明，供：
 *   - platforms/harmony/napi/hermitix_napi.cpp（ArkTS NAPI 胶水层）直接链接
 *   - scripts/cabi_probe.c（开发期 C ABI 自检，dlopen 方式加载）
 * 使用。符号与布局经本机 `objdump -p target/{profile}/libhermitix_bindings.dll`
 * 逐一核对（uniffi_hermitix_bindings_fn_func_* / ffi_hermitix_bindings_rustbuffer_*）。
 *
 * b1-1b 再生同步：connect 由 2 参变 3 参（addr, pin, identity_dir，均为
 * RustBuffer 字符串）；权威签名 = uniffi 生成头
 * bindings/swift/hermitixFFI.h 的 fn_func_connect。identity_dir 空串 = Rust 侧
 * 回落默认身份目录（b1 契约，见 hermitix-bindings/src/lib.rs）。
 * 与 Rust 端 crates/hermitix-bindings/src/hermitix.udl 的对应关系：
 *   namespace 函数 list_hosts/connect/core_version  -> fn_func_*
 *   interface Session 的方法                     -> fn_method_session_*
 *   Session 句柄生命周期                         -> fn_clone_session / fn_free_session
 *   RustBuffer/RustCallStatus                    -> 值类型与状态结构，布局必须一致
 *
 * 注意：所有序列化整数字节序均为【大端】（与 uniffi Kotlin/Swift 生成代码一致）。
 * 字符串顶层返回（String 作为返回值）的 RustBuffer 负载即裸 UTF-8 字节，无长度前缀；
 * 嵌套在记录/序列中的字符串带 4 字节大端长度前缀（见 hermitix_ffi_abi.h）。
 */

#ifndef HERMITIX_FFI_H
#define HERMITIX_FFI_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* ---- 值类型（与 Rust `#[repr(C)]` 布局逐字段一致） ---- */

/* 对应 uniffi_core::RustBuffer { capacity: u64, len: u64, data: *mut u8 }。 */
typedef struct hermitix_RustBuffer {
    uint64_t capacity;
    uint64_t len;
    uint8_t *data;
} hermitix_RustBuffer;

/* 对应 uniffi_core::RustCallStatus { code: i8, error_buf: RustBuffer }。 */
typedef struct hermitix_RustCallStatus {
    int8_t code;
    hermitix_RustBuffer error_buf;
} hermitix_RustCallStatus;

/* RustCallStatusCode：Success=0 / Error=1 / UnexpectedError=2。 */
#define HERMITIX_CALL_SUCCESS 0
#define HERMITIX_CALL_ERROR 1
#define HERMITIX_CALL_UNEXPECTED 2

/* ---- UNIFFI 合同版本（uniffi 0.29.x 系列值 29） ---- */
#define HERMITIX_UNIFFI_CONTRACT_VERSION 29

/* ---- connect 签名校验和（u16，UDL 派生；b1-1b 的 3 参 connect） ----
 * 参数个数类 ABI 漂移不改变合同版本（仍 29），故胶水层在模块加载期
 * 单独校验该哨兵。取值与 uniffi 生成绑定一致
 * （bindings/swift/hermitix.swift 与 bindings/kotlin/.../hermitix.kt）。 */
#define HERMITIX_CHECKSUM_FUNC_CONNECT 60870

/* ---- FFI 错误族（与 hermitix.udl 的 [Error] interface 变体顺序一致，1 起） ---- */
#define HERMITIX_ERR_INVALID_ARGUMENT 1
#define HERMITIX_ERR_PROTOCOL 2
#define HERMITIX_ERR_CAPTURE 3
#define HERMITIX_ERR_ENCODE 4
#define HERMITIX_ERR_DECODE 5
#define HERMITIX_ERR_MEDIA 6
#define HERMITIX_ERR_CONFIG 7
#define HERMITIX_ERR_DISCOVERY 8
#define HERMITIX_ERR_INPUT 9
#define HERMITIX_ERR_NETWORK 10
#define HERMITIX_ERR_PIN_MISMATCH 11
#define HERMITIX_ERR_PIN_LOCKED 12
#define HERMITIX_ERR_TRUST_REVOKED 13

/* ---- 稳定错误码（u16，高 4 位为域） ----
 *
 * 口径唯一真相源：crates/hermitix-core/src/error_codes.rs（R-12）。
 * 具体条件复用权威登记码，泛化子系统错误用该域的泛化槽 0xX00F。
 * 本文件由机检 real_error_codes_stay_aligned_across_docs_and_napi 盯住：
 * 改这里而不改 core 登记表（或反之）→ 测试当场变红。
 */
#define HERMITIX_CODE_INVALID_ARGUMENT 0xA00F
#define HERMITIX_CODE_PROTOCOL 0x200F
#define HERMITIX_CODE_CAPTURE 0x300F
#define HERMITIX_CODE_ENCODE 0x300F
#define HERMITIX_CODE_DECODE 0x400F
#define HERMITIX_CODE_MEDIA 0x700F
#define HERMITIX_CODE_CONFIG 0xA001
#define HERMITIX_CODE_DISCOVERY 0x100F
#define HERMITIX_CODE_INPUT 0x500F
#define HERMITIX_CODE_NETWORK 0x800F
#define HERMITIX_CODE_PIN_MISMATCH 0x1003
#define HERMITIX_CODE_PIN_LOCKED 0x1004
#define HERMITIX_CODE_TRUST_REVOKED 0x9002

/* ---- 导出的 C ABI 函数（namespace hermitix / bindings crate：hermitix_bindings） ---- */

/* 分配/释放：Rust 侧分配器，跨 FFI 缓冲必须经此分配（Rust 侧接管所有权）。 */
hermitix_RustBuffer ffi_hermitix_bindings_rustbuffer_alloc(uint64_t size,
                                                           hermitix_RustCallStatus *status);
void ffi_hermitix_bindings_rustbuffer_free(hermitix_RustBuffer buf,
                                           hermitix_RustCallStatus *status);

/* namespace 函数。 */
hermitix_RustBuffer uniffi_hermitix_bindings_fn_func_list_hosts(uint64_t timeout_ms,
                                                                hermitix_RustCallStatus *status);
/* connect(addr, pin, identity_dir)：b1-1b 再生后 3 参 ABI（权威 = uniffi 生成头
 * hermitixFFI.h）；identity_dir 空串 = Rust 侧回落默认身份目录（b1 契约）。 */
void *uniffi_hermitix_bindings_fn_func_connect(hermitix_RustBuffer addr,
                                               hermitix_RustBuffer pin,
                                               hermitix_RustBuffer identity_dir,
                                               hermitix_RustCallStatus *status);
hermitix_RustBuffer uniffi_hermitix_bindings_fn_func_core_version(hermitix_RustCallStatus *status);

/* interface Session 方法（handle 来自 connect，Arc<Session> 指针）。 */
uint64_t uniffi_hermitix_bindings_fn_method_session_epoch(void *handle,
                                                          hermitix_RustCallStatus *status);
hermitix_RustBuffer uniffi_hermitix_bindings_fn_method_session_peer_addr(void *handle,
                                                                        hermitix_RustCallStatus *status);
hermitix_RustBuffer uniffi_hermitix_bindings_fn_method_session_session_id_hex(
    void *handle, hermitix_RustCallStatus *status);

/* Session 句柄生命周期。 */
void *uniffi_hermitix_bindings_fn_clone_session(void *handle);
void uniffi_hermitix_bindings_fn_free_session(void *handle);

/* 合同版本校验：应等于 HERMITIX_UNIFFI_CONTRACT_VERSION。 */
uint32_t ffi_hermitix_bindings_uniffi_contract_version(void);

/* connect 签名校验和：应等于 HERMITIX_CHECKSUM_FUNC_CONNECT。 */
uint16_t uniffi_hermitix_bindings_checksum_func_connect(void);

#ifdef __cplusplus
}
#endif

#endif /* HERMITIX_FFI_H */
