package com.hermitix.twin.shell

import android.graphics.Bitmap
import android.os.SystemClock
import android.util.Log
import android.view.View
import android.widget.ImageView
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

/**
 * 视频渲染：最新帧槽（latest-frame slot）+ 单线程渲染队列 + 主线程显示
 * （语义对齐 macOS 壳 VideoRenderer.swift）。
 *
 * 线程模型（设计 §2.1 背压契约）：
 * - submit() 在 Rust 分发线程同步执行：只做写槽 + 至多调度一次渲染，从不等待、从不渲染
 *   （Rust 线程被阻塞会拖停整条分发管线，12s 看门狗兜底）；
 * - renderPass() 在专属单线程队列：BGRA8 → Bitmap 构造；
 * - imageView.setImageBitmap marshal 回主线程（Android UI 纪律）。
 * 节流双保险：① 槽位丢旧留新（渲染跟不上时中间帧自然被覆盖）；
 * ② 硬上限 ≤30fps（距上次显示 <33ms 的帧直接丢弃）。
 *
 * 字节语义：UDL 明确对端为 BGRA8 非预乘（hermitix.udl:99）。Android Bitmap ARGB_8888
 * 的内存字节序恰为 B,G,R,A（小端 int 0xAARRGGBB），与 BGRA8 输入一致 →
 * copyPixelsFromBuffer 直接拷贝、免通道交换（对应 macOS 壳 BGRA→RGBA 交换 + CGImage.last 组合；
 * 若首跑红蓝互换，说明对端实际是 RGBA——此假设记入回报）。
 *
 * 拷贝语义差异（重要）：Swift 侧 Data 是 uniffi 对 Rust 缓冲的零拷贝视图（须深拷贝）；
 * uniffi 0.29 Kotlin 的 ByteArray 是 lift 时复制（hermitix.kt FfiConverterByteArray.read：
 * ByteArray(len) + buf.get 复制，且 liftFromRustBuffer 在 read 之后才 free RustBuffer）
 * → 本壳无需额外深拷贝，槽内直接引用回调数组。
 */
class VideoRenderer(
    private val imageView: ImageView,
    private val placeholder: View?,
) {
    private class Frame(
        val frameId: ULong,
        val width: Int,
        val height: Int,
        val pixels: ByteArray,
    )

    private val lock = Any()
    private var pendingFrame: Frame? = null
    private val renderScheduled = AtomicBoolean(false)
    private val renderExecutor = Executors.newSingleThreadExecutor { r ->
        Thread(r, "hermitix-video-render").apply { isDaemon = true }
    }

    private var lastDisplayMs = 0L

    // e2e 统计（阶段3 证据要求：帧流计数）：submit=到达 Rust 分发的帧数，displayed=实际上屏帧数。
    // P10：AtomicLong——submit 在 Rust 分发线程、renderPass 在渲染队列线程、overlay 采样在主线程
    // （跨线程读写）；日志格式不变（e2e 口径不动）。
    private val submittedCount = AtomicLong(0L)
    private val displayedCount = AtomicLong(0L)

    /** 上屏字节累计（P10 overlay MB/s 采样口径；与帧计数同线程归属）。 */
    private val displayedBytes = AtomicLong(0L)

    /** 由 Rust 分发线程调用（MediaSink.onVideoFrame）。有界非阻塞。 */
    fun submit(frameId: ULong, width: UInt, height: UInt, data: ByteArray) {
        val w = width.toInt()
        val h = height.toInt()
        if (w <= 0 || h <= 0 || data.size != w * h * 4) return
        submittedCount.incrementAndGet()
        synchronized(lock) {
            pendingFrame = Frame(frameId, w, h, data)
            // 至多调度一次渲染：已在队列上的块会取到最新槽（丢旧留新）。
            if (renderScheduled.compareAndSet(false, true)) {
                renderExecutor.execute { renderPass() }
            }
        }
    }

    private fun renderPass() {
        val frame: Frame?
        synchronized(lock) {
            frame = pendingFrame
            pendingFrame = null
            renderScheduled.set(false)
        }
        if (frame == null) return
        val now = SystemClock.uptimeMillis()
        if (lastDisplayMs != 0L && now - lastDisplayMs < MIN_DISPLAY_MS) {
            // 30fps 上限：丢弃本帧（下一帧到达会重新触发调度）。
            return
        }
        lastDisplayMs = now
        val bmp = makeBitmap(frame) ?: return
        val displayed = displayedCount.incrementAndGet()
        displayedBytes.addAndGet(frame.pixels.size.toLong())
        if (displayed % 30 == 0L) {
            Log.i(TAG, "video stats: submitted=${submittedCount.get()} displayed=$displayed")
        }
        imageView.post {
            placeholder?.visibility = View.GONE
            imageView.setImageBitmap(bmp)
        }
    }

    /** 断开/重连时清槽（已上屏的最后一帧保留展示）。 */
    fun reset() {
        synchronized(lock) {
            pendingFrame = null
        }
    }

    /** P10 overlay 统计采样（主线程 1Hz）：上屏帧数/字节累计（重连不重置——e2e 日志同口径）。 */
    fun displayedFrames(): Long = displayedCount.get()

    fun displayedBytesTotal(): Long = displayedBytes.get()

    /** 销毁清理：丢弃待渲染帧并停渲染队列。 */
    fun shutdown() {
        synchronized(lock) {
            pendingFrame = null
            renderScheduled.set(false)
        }
        renderExecutor.shutdownNow()
    }

    private fun makeBitmap(f: Frame): Bitmap? {
        val n = f.width * f.height * 4
        if (f.pixels.size != n) return null
        return try {
            val bmp = Bitmap.createBitmap(f.width, f.height, Bitmap.Config.ARGB_8888)
            // nativeOrder = 小端：B,G,R,A 字节 → 0xAARRGGBB int，与 BGRA8 输入一致。
            val buf = ByteBuffer.wrap(f.pixels).order(ByteOrder.nativeOrder())
            bmp.copyPixelsFromBuffer(buf)
            bmp
        } catch (e: Throwable) {
            Log.w(TAG, "makeBitmap failed: ${e.message}")
            null
        }
    }

    companion object {
        private const val TAG = "HermitixShell"

        /** 30fps 上限（ms）：设计 §2.1「壳不得阻塞」+ 任务书节流要求。 */
        private const val MIN_DISPLAY_MS = 1000L / 30
    }
}
