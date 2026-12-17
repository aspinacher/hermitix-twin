package com.hermitix.twin.shell

import android.os.Handler
import uniffi.hermitix.MediaSink

/**
 * MediaSink（UDL callback interface）的壳实现。
 * 签名逐一对齐 bindings/kotlin/uniffi/hermitix/hermitix.kt:2566-2594（生成物，勿改）：
 *   onVideoFrame(frameId: ULong, width: UInt, height: UInt, data: ByteArray)
 *   onVideoError(code: UShort, message: String)
 *   onAudioFrame(seq: ULong, pcm: ByteArray)
 *   onInputNack(seq: UInt, reason: String, code: UShort)
 *   onSessionLost(code: UShort, message: String)
 *
 * 线程纪律（设计 §2.1 背压契约）：全部 5 个回调在 Rust 管线线程同步触发，
 * 本类只做有界非阻塞工作：
 * - 视频：VideoRenderer.submit（最新帧槽，丢旧留新）；
 * - 音频：AudioRing.push（经 AudioOutput.submit，短临界区）；
 * - 状态类（错误/Nack/lost）：主线程 Handler.post，绝不等待。
 *
 * bytes 语义：uniffi 0.29 Kotlin lift bytes 为复制语义（ByteArray 独立副本，
 * 见 VideoRenderer 头注）→ 本类无需深拷贝，可直接把 data/pcm 引用交给下游。
 */
class ShellMediaSink(
    private val renderer: VideoRenderer,
    private val audio: AudioOutput,
    private val ui: Handler,
    private val statusHandler: (String) -> Unit,
    private val lostHandler: (UShort, String) -> Unit,
) : MediaSink {

    override fun onVideoFrame(frameId: ULong, width: UInt, height: UInt, data: ByteArray) {
        renderer.submit(frameId, width, height, data)
    }

    override fun onVideoError(code: UShort, message: String) {
        // 非致命（丢帧不拆会话）：状态行非模态提示。
        val text = "视频非致命错误（0x${ErrorText.hex(code)}）：$message"
        ui.post { statusHandler(text) }
    }

    override fun onAudioFrame(seq: ULong, pcm: ByteArray) {
        audio.submit(pcm)
    }

    override fun onInputNack(seq: UInt, reason: String, code: UShort) {
        // 主机输入回执失败：非模态提示（设计 §2.3 / model.rs Nack 注释：3 秒级提示）。
        val text = "主机拒绝输入 seq=$seq（0x${ErrorText.hex(code)}）：$reason"
        ui.post { statusHandler(text) }
    }

    override fun onSessionLost(code: UShort, message: String) {
        // 会话终断：v1 不自动重连（壳驱动语义，设计 §2.1/O2）——转主线程提示。
        ui.post { lostHandler(code, message) }
    }
}
