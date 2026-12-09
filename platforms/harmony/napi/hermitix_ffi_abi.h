/*
 * Hermitix Twin — UNIFFI C ABI 字节编解码辅助（M3-T01）。
 *
 * 纯 C（C++ 可包含），无外部依赖除标准库。封装三类布局：
 *
 * 1) 顶层返回值（RustBuffer 负载）：
 *    - string 返回值：裸 UTF-8 字节，无前缀（len 即字节数）
 *    - 序列返回值：   [i32 BE count][item...]，item 为其自身布局
 * 2) 记录 DeviceEntry（嵌套在序列中）：
 *    [string id][string name][string addr][u8 paired]
 *    其中嵌套 string = [i32 BE len][utf8 bytes]
 * 3) 错误缓冲（RustCallStatus.error_buf，仅在 code==1 时有效）：
 *    [i32 BE variant][u16 BE code][string message]，
 *    variant 为 hermitix_ffi.h 的 HERMITIX_ERR_*（1 起）。
 *
 * 字节序一律大端 —— 与 uniffi 0.29.5 生成的 Kotlin/Swift 绑定一致
 * （见 bindings/kotlin/uniffi/hermitix/hermitix.kt 的 FfiConverterString/Sequence）。
 *
 * 所有权约定：
 * - Rust 返回的 RustBuffer 由调用方接管：读取后必须
 *   `ffi_hermitix_bindings_rustbuffer_free(buf, &st)` 释放；
 * - 传给 Rust 的字符串缓冲必须由 `ffi_hermitix_bindings_rustbuffer_alloc`
 *   分配（Rust 侧 free 走同一分配器），直接 malloc 会导致分配器不匹配。
 */

#ifndef HERMITIX_FFI_ABI_H
#define HERMITIX_FFI_ABI_H

#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "hermitix_ffi.h"

#ifdef __cplusplus
extern "C" {
#endif

/* ---- 大端读取（边界检查，越界返回 0 并置 err） ---- */

static inline uint32_t hx_read_u32(const uint8_t **p, const uint8_t *end, int *err) {
    if (*p + 4 > end) {
        *err = 1;
        return 0;
    }
    uint32_t v = ((uint32_t)(*p)[0] << 24) | ((uint32_t)(*p)[1] << 16) |
                 ((uint32_t)(*p)[2] << 8) | (uint32_t)(*p)[3];
    *p += 4;
    return v;
}

static inline uint16_t hx_read_u16(const uint8_t **p, const uint8_t *end, int *err) {
    if (*p + 2 > end) {
        *err = 1;
        return 0;
    }
    uint16_t v = (uint16_t)(((uint16_t)(*p)[0] << 8) | (uint16_t)(*p)[1]);
    *p += 2;
    return v;
}

static inline uint8_t hx_read_u8(const uint8_t **p, const uint8_t *end, int *err) {
    if (*p + 1 > end) {
        *err = 1;
        return 0;
    }
    uint8_t v = (*p)[0];
    *p += 1;
    return v;
}

/*
 * 读嵌套字符串（[i32 BE len][bytes]）。输出可为 NULL（跳过）。
 * 写入以 NUL 结尾（便于当 C 字符串用）；出参 str_len 可为 NULL。
 */
static inline void hx_read_string(const uint8_t **p, const uint8_t *end, char *out,
                                  size_t out_cap, size_t *str_len, int *err) {
    if (*err) return;
    uint32_t n = hx_read_u32(p, end, err);
    if (*err) return;
    if (*p + n > end) {
        *err = 1;
        return;
    }
    if (str_len) *str_len = n;
    if (out) {
        size_t copy = n < out_cap - 1 ? n : out_cap - 1;
        memcpy(out, *p, copy);
        out[copy] = '\0';
    }
    *p += n;
}

/* 读顶层裸字符串返回（RustBuffer 负载即字节，无前缀）。 */
static inline void hx_read_toplevel_string(const hermitix_RustBuffer *buf, char *out,
                                            size_t out_cap, int *err) {
    if (*err) return;
    if (!buf->data || buf->len + 1 > out_cap) {
        *err = 1;
        return;
    }
    memcpy(out, buf->data, (size_t)buf->len);
    out[buf->len] = '\0';
}

/* ---- 设备列表条目 ---- */

#define HX_DEVICE_ID_MAX 128
#define HX_DEVICE_NAME_MAX 128
#define HX_DEVICE_ADDR_MAX 64

typedef struct hx_device_entry {
    char id[HX_DEVICE_ID_MAX];
    char name[HX_DEVICE_NAME_MAX];
    char addr[HX_DEVICE_ADDR_MAX];
    uint8_t paired;
} hx_device_entry_t;

#define HX_DEVICE_LIST_MAX 64

typedef struct hx_device_list {
    hx_device_entry_t items[HX_DEVICE_LIST_MAX];
    size_t count;
} hx_device_list_t;

/*
 * 解析 list_hosts 的返回缓冲：[i32 count][DeviceEntry...]。
 * 返回值：0 成功；非 0 为解析失败（布局不符或容量不足，截断并置 err）。
 */
static inline int hx_parse_device_list(const hermitix_RustBuffer *buf, hx_device_list_t *out,
                                       int *err) {
    *err = 0;
    out->count = 0;
    if (buf->len == 0 && !buf->data) {
        return 0; /* 空列表：缓冲合法（容量 0） */
    }
    const uint8_t *p = buf->data;
    const uint8_t *end = buf->data + buf->len;
    uint32_t count = hx_read_u32(&p, end, err);
    if (*err) return 1;
    if (count > HX_DEVICE_LIST_MAX) {
        *err = 1;
        return 1;
    }
    for (uint32_t i = 0; i < count; i++) {
        hx_device_entry_t *d = &out->items[i];
        size_t len = 0;
        hx_read_string(&p, end, d->id, sizeof d->id, &len, err);
        if (*err) return 1;
        hx_read_string(&p, end, d->name, sizeof d->name, &len, err);
        if (*err) return 1;
        hx_read_string(&p, end, d->addr, sizeof d->addr, &len, err);
        if (*err) return 1;
        d->paired = hx_read_u8(&p, end, err);
        if (*err) return 1;
    }
    out->count = count;
    return 0;
}

/* ---- 错误 ---- */

#define HX_ERR_MESSAGE_MAX 512
#define HX_ERR_FAMILY_MAX 24

typedef struct hx_ffi_error {
    int variant;                 /* HERMITIX_ERR_*（0=未知） */
    uint16_t code;               /* 稳定 u16 码 */
    char family[HX_ERR_FAMILY_MAX]; /* 家族名：InvalidArgument/Protocol/... */
    char message[HX_ERR_MESSAGE_MAX];
} hx_ffi_error_t;

/* 变体号 -> 家族名（UDL [Error] interface 的成员顺序，1 起）。 */
static inline const char *hx_error_family(int variant) {
    switch (variant) {
        case HERMITIX_ERR_INVALID_ARGUMENT: return "InvalidArgument";
        case HERMITIX_ERR_PROTOCOL:         return "Protocol";
        case HERMITIX_ERR_CAPTURE:           return "Capture";
        case HERMITIX_ERR_ENCODE:            return "Encode";
        case HERMITIX_ERR_DECODE:            return "Decode";
        case HERMITIX_ERR_MEDIA:             return "Media";
        case HERMITIX_ERR_CONFIG:            return "Config";
        case HERMITIX_ERR_DISCOVERY:         return "Discovery";
        case HERMITIX_ERR_INPUT:             return "Input";
        case HERMITIX_ERR_NETWORK:           return "Network";
        case HERMITIX_ERR_PIN_MISMATCH:      return "PinMismatch";
        case HERMITIX_ERR_PIN_LOCKED:        return "PinLocked";
        case HERMITIX_ERR_TRUST_REVOKED:     return "TrustRevoked";
        default:                             return "Unknown";
    }
}

/*
 * 解析错误缓冲：[i32 variant][u16 code][string message]。
 * UnexpectedError(code==2) 时 error_buf 是裸消息字符串（无变体前缀）——
 * 由调用方分别处理；本函数仅用于 code==1 的类型化错误。
 */
static inline int hx_parse_error(const hermitix_RustBuffer *buf, hx_ffi_error_t *out, int *err) {
    *err = 0;
    memset(out, 0, sizeof *out);
    if (buf->len == 0 && !buf->data) {
        out->variant = 0;
        out->code = HERMITIX_CODE_NETWORK;
        snprintf(out->family, sizeof out->family, "%s", "Unknown");
        snprintf(out->message, sizeof out->message, "%s", "(空错误缓冲)");
        return 1;
    }
    const uint8_t *p = buf->data;
    const uint8_t *end = buf->data + buf->len;
    out->variant = (int)hx_read_u32(&p, end, err);
    if (*err) return 1;
    out->code = hx_read_u16(&p, end, err);
    if (*err) return 1;
    size_t len = 0;
    hx_read_string(&p, end, out->message, sizeof out->message, &len, err);
    if (*err) return 1;
    snprintf(out->family, sizeof out->family, "%s", hx_error_family(out->variant));
    return 0;
}

/* ---- 字符串下传（lower） ---- */

/*
 * 把 C 字符串转成 RustBuffer（经 Rust 分配器）。
 * alloc 为 ffi_hermitix_bindings_rustbuffer_alloc 的函数指针；
 * Rust 侧接管该缓冲所有权并在 lift 时释放，调用方不得再 free。
 */
typedef hermitix_RustBuffer (*hx_alloc_fn)(uint64_t, hermitix_RustCallStatus *);

static inline int hx_string_to_buffer(const char *s, size_t len, hx_alloc_fn alloc,
                                      hermitix_RustBuffer *out, int *err) {
    *err = 0;
    if (len > 0x7fffffff) {
        *err = 1;
        return 1;
    }
    hermitix_RustCallStatus st = {0, {0, 0, NULL}};
    *out = alloc((uint64_t)len, &st);
    if (st.code != HERMITIX_CALL_SUCCESS || !out->data) {
        *err = 1;
        return 1;
    }
    if (len > 0) memcpy(out->data, s, len);
    return 0;
}

#ifdef __cplusplus
}
#endif

#endif /* HERMITIX_FFI_ABI_H */