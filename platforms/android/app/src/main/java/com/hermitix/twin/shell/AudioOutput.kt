package com.hermitix.twin.shell

import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.util.Log

/**
 * 音频播放：AudioTrack MODE_STREAM 48kHz 立体声 i16 LE（任务书口径；
 * 对应 macOS 壳 AVAudioEngine + AVAudioSourceNode 拉式播放）。
 *
 * 线程归属：
 * - submit()：Rust 音频线程（MediaSink.onAudioFrame）→ 环形缓冲写入，有界非阻塞；
 * - 播放线程：从环形缓冲拉数据写 AudioTrack（MODE_STREAM write 自带缓冲节流），
 *   欠载补零静音（与核心「全零静音帧」语义一致）；
 * - start()/stop()：主线程。音频失败不阻断视频主流程（返回错误文案）。
 */
class AudioOutput {
    private val ring = AudioRing()
    private var track: AudioTrack? = null
    private var thread: Thread? = null

    @Volatile private var running = false

    // e2e 统计（阶段3 证据要求：音频帧流计数）：submitted=Rust 音频线程推入帧数，underrun=欠载补零次数。
    private var submittedCount = 0L
    private var underrunCount = 0L

    /** 由 Rust 音频线程调用：写入一帧 PCM（48kHz 立体声 i16 LE，1920B/10ms）。 */
    fun submit(pcm: ByteArray) {
        ring.push(pcm)
        submittedCount++
        if (submittedCount % 100 == 0L) {
            Log.i(TAG, "audio stats: submitted=$submittedCount underrun=$underrunCount")
        }
    }

    /** 启动播放；返回 null = 成功，否则为错误文案。 */
    fun start(): String? {
        if (running) return null
        val minBuf = AudioTrack.getMinBufferSize(
            SAMPLE_RATE, AudioFormat.CHANNEL_OUT_STEREO, AudioFormat.ENCODING_PCM_16BIT)
        if (minBuf <= 0) return "无法获取 AudioTrack 最小缓冲尺寸（$minBuf）"
        val chunk = AudioRing.FRAME_BYTES * 2 // 每次拉 20ms
        val bufSize = maxOf(minBuf, chunk * 4)
        val t = try {
            AudioTrack(
                AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                    .build(),
                AudioFormat.Builder()
                    .setSampleRate(SAMPLE_RATE)
                    .setChannelMask(AudioFormat.CHANNEL_OUT_STEREO)
                    .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                    .build(),
                bufSize,
                AudioTrack.MODE_STREAM,
                AudioManager.AUDIO_SESSION_ID_GENERATE,
            )
        } catch (e: Throwable) {
            return "AudioTrack 创建失败：${e.message}"
        }
        t.play()
        track = t
        running = true
        val th = Thread({
            try {
                while (running) {
                    val data = ring.pop(chunk)
                    val out = if (data.size == chunk) {
                        data
                    } else {
                        // 欠载补零静音（core 语义：欠载 = 全零静音帧）。
                        underrunCount++
                        val z = ByteArray(chunk)
                        data.copyInto(z)
                        z
                    }
                    if (t.write(out, 0, chunk) < 0) break
                }
            } catch (e: Throwable) {
                // release/stop 后 write 会抛——循环退出即可。
                Log.d(TAG, "audio playback loop end: ${e.message}")
            }
        }, "hermitix-audio")
        th.isDaemon = true
        thread = th
        th.start()
        return null
    }

    /** 停止并释放（断开/销毁调用；主线程）。 */
    fun stop() {
        if (!running) return
        running = false
        try {
            thread?.join(500)
        } catch (_: InterruptedException) {
        }
        thread = null
        try {
            track?.stop()
        } catch (_: Throwable) {
        }
        try {
            track?.release()
        } catch (_: Throwable) {
        }
        track = null
        ring.reset()
    }

    companion object {
        private const val TAG = "HermitixShell"
        private const val SAMPLE_RATE = 48000
    }
}
