/*
 * Hermitix Twin — ArkTS NAPI 胶水层（M3-T01）。
 *
 * 职责：把 UNIFFI C ABI（hermitix_ffi.h，符号经 cabi_probe 实证）包装为
 * ArkTS 可调用的原生模块 `libhermitix_napi.so`。不做任何业务逻辑。
 *
 * 序列化约定（uniffi 0.29 C ABI，全部大端，与 hermitix_ffi_abi.h 一致）：
 *   - 字符串【参数】：RustBuffer 负载 = i32 长度 + UTF-8 字节（负缓冲须经
 *     ffi_hermitix_bindings_rustbuffer_alloc 分配，用后 rustbuffer_free 归还）；
 *   - 字符串【返回】：RustBuffer 负载 = 裸 UTF-8（无长度前缀）；
 *   - sequence<DeviceEntry>：i32 元素数 + 逐项 { string id, name, addr; u8 paired }；
 *   - 错误（RustCallStatus.code==1）：i32 变体号（1 起，对应 hermitix_ffi.h
 *     HERMITIX_ERR_*）+ u16 code + i32 长度 + UTF-8 message；
 *   - code==2（Unexpected/panic）：直接抛通用错误。
 *
 * ABI 同步（b1-1b）：connect 为 3 参（addr, pin, identity_dir，均为 RustBuffer
 * 字符串）；identity_dir 空串 = Rust 侧回落默认身份目录（b1 契约）。模块加载期
 * 另校验 connect 签名校验和（checksum_func_connect），把参数个数类 ABI 漂移
 * 变成加载期尽早失败。
 * 协议语义（2026-11-28 HXP1 升级）：PIN 不一致在握手期即被拒绝，
 * ArkTS 侧收到的错误为 PinMismatch 族 code=0x1003（DIS 域）。
 */

#include "napi/native_api.h"
#include "hermitix_ffi.h"
#include "hermitix_ffi_abi.h"

#include <string>
#include <vector>
#include <cstring>

namespace {

/* ---------------- RustBuffer / 错误处理小工具 ---------------- */

/* 把 C++ 字符串打包成 uniffi 字符串参数（i32 长度 + UTF-8，缓冲来自 rustbuffer_alloc）。 */
hermitix_RustBuffer pack_string(const std::string &s) {
    hermitix_RustCallStatus st{};
    hermitix_RustBuffer buf =
        ffi_hermitix_bindings_rustbuffer_alloc(s.size() + 4, &st);
    if (st.code != HERMITIX_CALL_SUCCESS) {
        /* 分配失败：返回空缓冲（调用方检查 st 后已抛错）。 */
        return hermitix_RustBuffer{0, 0, nullptr};
    }
    uint32_t len = static_cast<uint32_t>(s.size());
    buf.data[0] = static_cast<uint8_t>(len >> 24);
    buf.data[1] = static_cast<uint8_t>(len >> 16);
    buf.data[2] = static_cast<uint8_t>(len >> 8);
    buf.data[3] = static_cast<uint8_t>(len);
    if (!s.empty()) {
        std::memcpy(buf.data + 4, s.data(), s.size());
    }
    return buf;
}

/* 归还参数缓冲（Rust 侧分配器）。 */
void free_buffer(hermitix_RustBuffer buf) {
    hermitix_RustCallStatus st{};
    ffi_hermitix_bindings_rustbuffer_free(buf, &st);
}

/* 错误变体名（顺序 = hermitix.udl [Error] interface 成员顺序，1 起）。 */
const char *error_variant_name(int32_t variant) {
    switch (variant) {
        case 1: return "InvalidArgument";
        case 2: return "Protocol";
        case 3: return "Capture";
        case 4: return "Encode";
        case 5: return "Decode";
        case 6: return "Media";
        case 7: return "Config";
        case 8: return "Discovery";
        case 9: return "Input";
        case 10: return "Network";
        case 11: return "PinMismatch";
        case 12: return "PinLocked";
        case 13: return "TrustRevoked";
        default: return "Unknown";
    }
}

/* 解析错误负载（i32 变体 + u16 code + i32 长度 + message）→ 抛 ArkTS Error。 */
napi_value throw_ffi_error(napi_env env, const hermitix_RustBuffer &err_buf) {
    int err = 0;
    const uint8_t *p = err_buf.data;
    const uint8_t *end = err_buf.data + err_buf.len;
    int32_t variant = static_cast<int32_t>(hx_read_u32(&p, end, &err));
    uint16_t code = 0;
    std::string message = "未知错误";
    if (!err && err_buf.len >= 6) {
        code = hx_read_u16(&p, end, &err);
        uint32_t mlen = hx_read_u32(&p, end, &err);
        if (!err && p + mlen <= end) {
            message.assign(reinterpret_cast<const char *>(p), mlen);
        }
    }
    char text[512];
    std::snprintf(text, sizeof text, "%s(0x%04X): %s",
                  error_variant_name(variant), code, message.c_str());

    napi_value msg = nullptr, js_err = nullptr;
    napi_create_string_utf8(env, text, NAPI_AUTO_LENGTH, &msg);
    napi_create_error(env, nullptr, msg, &js_err);
    /* 附带结构化字段，便于 ArkTS 按 code 分流提示（如 0x1003=配对码错误、0x1004=已锁定）。 */
    napi_value code_val = nullptr, name_val = nullptr;
    napi_create_uint32(env, code, &code_val);
    napi_set_named_property(env, js_err, "code", code_val);
    napi_create_string_utf8(env, error_variant_name(variant), NAPI_AUTO_LENGTH, &name_val);
    napi_set_named_property(env, js_err, "variant", name_val);
    napi_throw(env, js_err);
    return nullptr;
}

/* 通用调用后检查：code==1 → 结构化错误；code==2 → Unexpected。出错返回 true。 */
bool check_status(napi_env env, const hermitix_RustCallStatus &st) {
    if (st.code == HERMITIX_CALL_SUCCESS) {
        return false;
    }
    if (st.code == HERMITIX_CALL_ERROR) {
        throw_ffi_error(env, st.error_buf);
        if (st.error_buf.data != nullptr) {
            free_buffer(st.error_buf);
        }
        return true;
    }
    napi_value msg = nullptr, js_err = nullptr;
    napi_create_string_utf8(env, "FFI unexpected failure（Rust panic）",
                            NAPI_AUTO_LENGTH, &msg);
    napi_create_error(env, nullptr, msg, &js_err);
    napi_throw(env, js_err);
    return true;
}

/* RustBuffer（裸 UTF-8 字符串返回值）→ ArkTS string。 */
napi_value buffer_to_string(napi_env env, const hermitix_RustBuffer &buf) {
    napi_value result = nullptr;
    napi_create_string_utf8(env, reinterpret_cast<const char *>(buf.data),
                            static_cast<size_t>(buf.len), &result);
    return result;
}

/* ---------------- Session 句柄包装 ---------------- */

/* finalizer：JS 对象 GC 时释放 Arc<Session>。 */
void session_finalizer(napi_env env, void *data, void *hint) {
    (void)env;
    (void)hint;
    if (data != nullptr) {
        uniffi_hermitix_bindings_fn_free_session(data);
    }
}

napi_value session_id_hex(napi_env env, napi_callback_info info) {
    size_t argc = 0;
    napi_value this_arg = nullptr;
    napi_get_cb_info(env, info, &argc, nullptr, &this_arg, nullptr);
    void *handle = nullptr;
    napi_unwrap(env, this_arg, &handle);
    if (handle == nullptr) {
        napi_throw_error(env, nullptr, "Session 已释放");
        return nullptr;
    }
    hermitix_RustCallStatus st{};
    hermitix_RustBuffer out =
        uniffi_hermitix_bindings_fn_method_session_session_id_hex(handle, &st);
    if (check_status(env, st)) {
        return nullptr;
    }
    napi_value result = buffer_to_string(env, out);
    free_buffer(out);
    return result;
}

napi_value session_peer_addr(napi_env env, napi_callback_info info) {
    size_t argc = 0;
    napi_value this_arg = nullptr;
    napi_get_cb_info(env, info, &argc, nullptr, &this_arg, nullptr);
    void *handle = nullptr;
    napi_unwrap(env, this_arg, &handle);
    if (handle == nullptr) {
        napi_throw_error(env, nullptr, "Session 已释放");
        return nullptr;
    }
    hermitix_RustCallStatus st{};
    hermitix_RustBuffer out =
        uniffi_hermitix_bindings_fn_method_session_peer_addr(handle, &st);
    if (check_status(env, st)) {
        return nullptr;
    }
    napi_value result = buffer_to_string(env, out);
    free_buffer(out);
    return result;
}

napi_value session_epoch(napi_env env, napi_callback_info info) {
    size_t argc = 0;
    napi_value this_arg = nullptr;
    napi_get_cb_info(env, info, &argc, nullptr, &this_arg, nullptr);
    void *handle = nullptr;
    napi_unwrap(env, this_arg, &handle);
    if (handle == nullptr) {
        napi_throw_error(env, nullptr, "Session 已释放");
        return nullptr;
    }
    hermitix_RustCallStatus st{};
    uint64_t epoch = uniffi_hermitix_bindings_fn_method_session_epoch(handle, &st);
    if (check_status(env, st)) {
        return nullptr;
    }
    napi_value result = nullptr;
    napi_create_bigint_uint64(env, epoch, &result);
    return result;
}

/* ---------------- namespace 函数 ---------------- */

napi_value fn_core_version(napi_env env, napi_callback_info info) {
    (void)info;
    hermitix_RustCallStatus st{};
    hermitix_RustBuffer out = uniffi_hermitix_bindings_fn_func_core_version(&st);
    if (check_status(env, st)) {
        return nullptr;
    }
    napi_value result = buffer_to_string(env, out);
    free_buffer(out);
    return result;
}

napi_value fn_list_hosts(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value argv[1] = {nullptr};
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);
    double timeout_ms = 1500.0;
    if (argc >= 1) {
        napi_get_value_double(env, argv[0], &timeout_ms);
    }
    if (timeout_ms < 250.0) {
        timeout_ms = 250.0; /* mDNS 应答需要时间（与 Rust 侧下限一致） */
    }
    if (timeout_ms > 10000.0) {
        timeout_ms = 10000.0;
    }

    hermitix_RustCallStatus st{};
    hermitix_RustBuffer out = uniffi_hermitix_bindings_fn_func_list_hosts(
        static_cast<uint64_t>(timeout_ms), &st);
    if (check_status(env, st)) {
        return nullptr;
    }

    /* 解析 sequence<DeviceEntry>：i32 数量 + 逐项 string/string/string/bool。 */
    int perr = 0;
    const uint8_t *p = out.data;
    const uint8_t *end = out.data + out.len;
    uint32_t count = hx_read_u32(&p, end, &perr);
    if (count > 4096) { count = 4096; } /* 防御异常负载 */

    napi_value arr = nullptr;
    napi_create_array_with_length(env, count, &arr);
    for (uint32_t i = 0; i < count && !perr; ++i) {
        uint32_t ilen = 0;
        const char *fields[3] = {"id", "name", "addr"};
        napi_value item = nullptr;
        napi_create_object(env, &item);
        for (int f = 0; f < 3; ++f) {
            ilen = hx_read_u32(&p, end, &perr);
            if (perr || p + ilen > end) { perr = 1; break; }
            napi_value v = nullptr;
            napi_create_string_utf8(env, reinterpret_cast<const char *>(p),
                                    static_cast<size_t>(ilen), &v);
            napi_set_named_property(env, item, fields[f], v);
            p += ilen;
        }
        if (perr) { break; }
        uint8_t paired = hx_read_u8(&p, end, &perr);
        napi_value pv = nullptr;
        napi_get_boolean(env, paired != 0, &pv);
        napi_set_named_property(env, item, "paired", pv);
        napi_set_element(env, arr, static_cast<uint32_t>(i), item);
    }
    free_buffer(out);
    if (perr) {
        napi_throw_error(env, nullptr, "DeviceEntry 负载解析失败（ABI 版本不匹配？）");
        return nullptr;
    }
    return arr;
}

napi_value fn_connect(napi_env env, napi_callback_info info) {
    size_t argc = 3;
    napi_value argv[3] = {nullptr, nullptr, nullptr};
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);
    if (argc < 2) {
        napi_throw_type_error(env, nullptr,
                              "connect(addr, pin[, identityDir]) 至少需要两个参数");
        return nullptr;
    }
    /* identity_dir 可选：缺省/空串 = Rust 侧回落默认身份目录（b1 契约）。 */
    char addr[128] = {0}, pin[32] = {0}, identity_dir[256] = {0};
    size_t addr_len = 0, pin_len = 0, identity_dir_len = 0;
    napi_get_value_string_utf8(env, argv[0], addr, sizeof addr, &addr_len);
    napi_get_value_string_utf8(env, argv[1], pin, sizeof pin, &pin_len);
    if (argc >= 3) {
        napi_get_value_string_utf8(env, argv[2], identity_dir,
                                   sizeof identity_dir, &identity_dir_len);
    }

    hermitix_RustBuffer addr_buf = pack_string(addr);
    hermitix_RustBuffer pin_buf = pack_string(pin);
    hermitix_RustBuffer identity_buf = pack_string(identity_dir);
    hermitix_RustCallStatus st{};
    void *handle = uniffi_hermitix_bindings_fn_func_connect(
        addr_buf, pin_buf, identity_buf, &st);
    free_buffer(addr_buf);
    free_buffer(pin_buf);
    free_buffer(identity_buf);
    if (check_status(env, st)) {
        return nullptr;
    }

    /* Session 对象：external 持有 Arc<Session>，GC 时 free。 */
    napi_value external = nullptr;
    napi_create_external(env, handle, session_finalizer, nullptr, &external);
    napi_value obj = nullptr;
    napi_create_object(env, &obj);
    napi_set_named_property(env, obj, "_handle", external);

    napi_property_descriptor methods[] = {
        {"sessionIdHex", nullptr, session_id_hex, nullptr, nullptr, nullptr,
         napi_default, nullptr},
        {"peerAddr", nullptr, session_peer_addr, nullptr, nullptr, nullptr,
         napi_default, nullptr},
        {"epoch", nullptr, session_epoch, nullptr, nullptr, nullptr,
         napi_default, nullptr},
    };
    napi_define_properties(env, obj, sizeof(methods) / sizeof(methods[0]), methods);
    return obj;
}

/* ---------------- 模块注册 ---------------- */

napi_property_descriptor kExports[] = {
    {"coreVersion", nullptr, fn_core_version, nullptr, nullptr, nullptr,
     napi_default, nullptr},
    {"listHosts", nullptr, fn_list_hosts, nullptr, nullptr, nullptr,
     napi_default, nullptr},
    {"connect", nullptr, fn_connect, nullptr, nullptr, nullptr,
     napi_default, nullptr},
};

napi_value Init(napi_env env, napi_value exports) {
    /* 合同版本哨兵：不匹配说明 Rust 库与胶水层版本漂移，尽早失败。 */
    uint32_t contract = ffi_hermitix_bindings_uniffi_contract_version();
    if (contract != HERMITIX_UNIFFI_CONTRACT_VERSION) {
        napi_throw_error(env, nullptr,
                         "UNIFFI 合同版本不匹配（重编 libhermitix_bindings.a）");
        return exports;
    }
    /* connect 签名校验和哨兵：参数个数类 ABI 漂移（如 connect 2 参 → 3 参）
     * 不改变合同版本，故另按 UDL 派生校验和核验。 */
    uint16_t connect_checksum = uniffi_hermitix_bindings_checksum_func_connect();
    if (connect_checksum != HERMITIX_CHECKSUM_FUNC_CONNECT) {
        napi_throw_error(env, nullptr,
                         "connect 签名校验和不匹配（ABI 漂移，重编 libhermitix_bindings.a）");
        return exports;
    }
    napi_define_properties(env, exports,
                           sizeof(kExports) / sizeof(kExports[0]), kExports);
    return exports;
}

NAPI_MODULE(hermitix_napi, Init)

} /* namespace */
