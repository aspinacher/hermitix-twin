package com.hermitix.twin.shell

import uniffi.hermitix.HermitixFfiException

/**
 * HermitixFfiError → 用户话术（逐条对齐 macOS 壳 ErrorText.swift / 鸿蒙 demo 语义）。
 * 变体名 ↔ 码口径的唯一真相源 = crates/hermitix-core/src/error_codes.rs（R-12）；
 * 壳层按变体分流（UDL [Error] 语义），code 仅展示用。
 *
 * message 访问口径：e.message 直达变体原始 message 文本。上游 uniffi 0.29.5 模板对
 * `message` 字段生成的复合 getter（"code=X, message=Y"）已被构建期补丁移除——
 * 见 platforms/android/app/build.gradle.kts 的 patchUniffiKotlin 注释（lead 批准的 Option A）。
 */
object ErrorText {
    /**
     * 稳定错误码的展示形式（纯 hex，如 1003）：调用方模板自带 0x 前缀
     * （describe/reportSendError/handleSessionLost 均拼「0x${hex(...)}」），
     * 此处再带前缀会出「0x0x1003」双前缀（阶段3b R4 缺陷修复）。
     */
    fun hex(code: UShort): String = "%04X".format(code.toInt())

    /** context：「连接」「发现」「启动媒体」等操作名，用于区分同一错误家族的不同场景。 */
    fun describe(e: HermitixFfiException, context: String): String = when (e) {
        is HermitixFfiException.InvalidArgument ->
            "${context}失败（0x${hex(e.code)}）：${e.message}——请检查地址/配对码"
        is HermitixFfiException.Protocol ->
            "${context}失败（0x${hex(e.code)}）：协议错误 ${e.message}；若涉及组合键/触摸，可能为对端协议版本 < v2"
        is HermitixFfiException.Capture ->
            "${context}失败（0x${hex(e.code)}）：捕获错误 ${e.message}"
        is HermitixFfiException.Encode ->
            "${context}失败（0x${hex(e.code)}）：编码错误 ${e.message}"
        is HermitixFfiException.Decode ->
            "${context}失败（0x${hex(e.code)}）：解码错误 ${e.message}"
        is HermitixFfiException.Media ->
            "${context}失败（0x${hex(e.code)}）：媒体子系统错误 ${e.message}"
        is HermitixFfiException.Config ->
            "${context}失败（0x${hex(e.code)}）：配置错误 ${e.message}"
        is HermitixFfiException.Discovery ->
            "设备发现失败（0x${hex(e.code)}）：${e.message}——检查主机 mDNS 与本机防火墙"
        is HermitixFfiException.Input ->
            "${context}失败（0x${hex(e.code)}）：输入注入错误 ${e.message}"
        is HermitixFfiException.Network ->
            "${context}超时/不可达（0x${hex(e.code)}）：${e.message}——检查主机共享是否开启、防火墙是否放行"
        is HermitixFfiException.PinMismatch ->
            // 0x1003：码错可立即重试（与 PinLocked「须等待」严格区分，F-DIS-004）。
            "配对码不一致（0x${hex(e.code)}）：请核对主机大字展示的 6 位码（可立即重试）"
        is HermitixFfiException.PinLocked ->
            // message 已含「N 秒后可再试」（Rust 侧拼装），直接展示。
            e.message
        is HermitixFfiException.TrustRevoked ->
            "互信已撤销（0x${hex(e.code)}）：请在主机端重新配对——${e.message}"
    }

    /** 展示用码（reportSendError 拼话术用）。 */
    fun codeForDisplay(e: HermitixFfiException): UShort = when (e) {
        is HermitixFfiException.InvalidArgument -> e.code
        is HermitixFfiException.Protocol -> e.code
        is HermitixFfiException.Capture -> e.code
        is HermitixFfiException.Encode -> e.code
        is HermitixFfiException.Decode -> e.code
        is HermitixFfiException.Media -> e.code
        is HermitixFfiException.Config -> e.code
        is HermitixFfiException.Discovery -> e.code
        is HermitixFfiException.Input -> e.code
        is HermitixFfiException.Network -> e.code
        is HermitixFfiException.PinMismatch -> e.code
        is HermitixFfiException.PinLocked -> e.code
        is HermitixFfiException.TrustRevoked -> e.code
    }
}
