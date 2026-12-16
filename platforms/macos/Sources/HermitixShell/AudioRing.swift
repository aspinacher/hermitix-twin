// 线程安全字节环形缓冲：生产者 = Rust 音频线程（MediaSink.onAudioFrame），
// 消费者 = AVAudioEngine 渲染回调线程（AudioOutput 的 source node render block）。
//
// 容量 2s（200 帧 × 1920B）：满时丢最旧——保实时低延迟，不累积卡顿
//（核心侧欠载语义 = 投全零静音帧，见 hermitix.udl:103，壳侧同等处理）。
// 锁纪律：临界区均为有界 memcpy 级操作，两个线程互不嵌套等待（设计 §2.1）。
import Foundation

final class AudioRing {
    /// 一帧 PCM 字节数：48kHz 立体声 i16 LE × 10ms = 48000×2×2/100 = 1920。
    static let frameBytes = 1920

    private let capacity: Int
    private var storage: [UInt8]
    private var readOffset = 0
    private var writeOffset = 0
    private var count = 0
    private let lock = NSLock()

    init(capacityBytes: Int = 200 * AudioRing.frameBytes) {
        self.capacity = capacityBytes
        self.storage = [UInt8](repeating: 0, count: capacityBytes)
    }

    /// 生产者（Rust 音频线程）：写入一帧；满则丢最旧。有界非阻塞。
    func push(_ bytes: Data) {
        let n = bytes.count
        guard n > 0 else { return }
        lock.lock()
        if n >= capacity {
            // 异常大帧（正常恒 1920B）：只保留尾部 capacity 字节，丢弃更早数据。
            let src = Array(bytes.suffix(capacity))
            storage = src + [UInt8](repeating: 0, count: capacity - src.count)
            readOffset = 0
            writeOffset = 0
            count = capacity
            lock.unlock()
            return
        }
        if count + n > capacity {
            // 丢最旧：把读指针前移 drop 字节。
            let drop = count + n - capacity
            readOffset = (readOffset + drop) % capacity
            count -= drop
        }
        let first = min(n, capacity - writeOffset)
        for i in 0..<first {
            storage[writeOffset + i] = bytes[i]
        }
        if n > first {
            for i in 0..<(n - first) {
                storage[(writeOffset + first + i) % capacity] = bytes[first + i]
            }
        }
        writeOffset = (writeOffset + n) % capacity
        count += n
        lock.unlock()
    }

    /// 消费者（CoreAudio 渲染线程）：取至多 maxBytes 字节（可能更少=欠载）。
    /// 返回连续字节数组；调用方自行补零。
    func pop(maxBytes: Int) -> [UInt8] {
        lock.lock()
        defer { lock.unlock() }
        let n = min(maxBytes, count)
        guard n > 0 else { return [] }
        var out = [UInt8](repeating: 0, count: n)
        let first = min(n, capacity - readOffset)
        for i in 0..<first {
            out[i] = storage[readOffset + i]
        }
        if n > first {
            for i in 0..<(n - first) {
                out[first + i] = storage[(readOffset + first + i) % capacity]
            }
        }
        readOffset = (readOffset + n) % capacity
        count -= n
        return out
    }

    /// 断开/停止时清空（重连后从静音开始）。
    func reset() {
        lock.lock()
        readOffset = 0
        writeOffset = 0
        count = 0
        lock.unlock()
    }
}
