package com.hermitix.twin.shell

/**
 * 线程安全字节环形缓冲（语义逐条对齐 macOS 壳 AudioRing.swift）：
 * 生产者 = Rust 音频线程（MediaSink.onAudioFrame），消费者 = 播放线程（AudioOutput）。
 *
 * 容量 2s（200 帧 × 1920B）：满时丢最旧——保实时低延迟，不累积卡顿
 * （核心侧欠载语义 = 投全零静音帧，见 hermitix.udl:103，壳侧同等处理）。
 * 锁纪律：临界区均为有界 memcpy 级操作（synchronized 短临界区），两线程互不嵌套等待。
 */
class AudioRing(capacityBytes: Int = 200 * AudioRing.FRAME_BYTES) {

    companion object {
        /** 一帧 PCM 字节数：48kHz 立体声 i16 LE × 10ms = 48000×2×2/100 = 1920。 */
        const val FRAME_BYTES = 1920
    }

    private val capacity: Int = capacityBytes
    private val storage = ByteArray(capacity)
    private var readOffset = 0
    private var writeOffset = 0
    private var count = 0

    /** 生产者（Rust 音频线程）：写入一帧；满则丢最旧。有界非阻塞。 */
    @Synchronized
    fun push(bytes: ByteArray) {
        val n = bytes.size
        if (n == 0) return
        if (n >= capacity) {
            // 异常大帧（正常恒 1920B）：只保留尾部 capacity 字节，丢弃更早数据（同 macOS 壳）。
            storage.fill(0)
            System.arraycopy(bytes, n - capacity, storage, 0, capacity)
            readOffset = 0
            writeOffset = 0
            count = capacity
            return
        }
        if (count + n > capacity) {
            // 丢最旧：把读指针前移 drop 字节。
            val drop = count + n - capacity
            readOffset = (readOffset + drop) % capacity
            count -= drop
        }
        val first = minOf(n, capacity - writeOffset)
        System.arraycopy(bytes, 0, storage, writeOffset, first)
        if (n > first) {
            System.arraycopy(bytes, first, storage, 0, n - first)
        }
        writeOffset = (writeOffset + n) % capacity
        count += n
    }

    /** 消费者（播放线程）：取至多 maxBytes 字节（可能更少=欠载；调用方自行补零）。 */
    @Synchronized
    fun pop(maxBytes: Int): ByteArray {
        val n = minOf(maxBytes, count)
        if (n <= 0) return ByteArray(0)
        val out = ByteArray(n)
        val first = minOf(n, capacity - readOffset)
        System.arraycopy(storage, readOffset, out, 0, first)
        if (n > first) {
            System.arraycopy(storage, 0, out, first, n - first)
        }
        readOffset = (readOffset + n) % capacity
        count -= n
        return out
    }

    /** 断开/停止时清空（重连后从静音开始）。 */
    @Synchronized
    fun reset() {
        readOffset = 0
        writeOffset = 0
        count = 0
    }
}
