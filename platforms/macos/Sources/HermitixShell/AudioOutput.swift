// 音频播放：AVAudioEngine + AVAudioSourceNode（拉式播放）。
//
// 线程归属：
// - submit()：Rust 音频线程（MediaSink.onAudioFrame）→ 环形缓冲写入，有界非阻塞；
// - render 回调：CoreAudio 渲染线程从环形缓冲拉数据（NSLock 短临界区），
//   i16 LE → Float32 转换 + 欠载补零静音（与核心欠载语义一致）；
// - start()/stop()：主线程。
//
// ⚠ 盲写注意：AVAudioSourceNode render block 的参数形态以本机 SDK 的 AVFAudio 为准，
// 本文件按「frameCount 标量 + bufferList 可选」书写；若首编报类型不匹配，
// 两种备选形态见 README 首编检查清单第 1 条（改法都是一行级）。
import AVFoundation
import CoreAudio

final class AudioOutput {
    private let ring = AudioRing()
    private var engine: AVAudioEngine?
    private var sourceNode: AVAudioSourceNode?
    private(set) var isRunning = false

    /// 由 Rust 音频线程调用：写入一帧 PCM（48kHz 立体声 i16 LE，1920B/10ms）。
    func submit(pcm: Data) {
        ring.push(pcm)
    }

    /// 启动播放；返回 nil = 成功，否则为错误文案（音频失败不阻断视频主流程）。
    @discardableResult
    func start() -> String? {
        guard !isRunning else { return nil }
        let engine = AVAudioEngine()
        guard let fmt = AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 2) else {
            return "无法创建 48kHz/2ch Float32 音频格式"
        }
        let ring = self.ring
        let node = AVAudioSourceNode(format: fmt) { [weak ring] _, _, frameCount, bufferList -> OSStatus in
            // 二审 B1：AVAudioSourceNode.h（NS_ASSUME_NONNULL）第 4 参导入为非可选——去条件绑定。
            guard let ring = ring else { return noErr }
            let abl = UnsafeMutableAudioBufferListPointer(bufferList)
            let frames = Int(frameCount)
            guard frames > 0, abl.count >= 2 else { return noErr }
            // 从环形缓冲拉 i16 LE 交织字节（每采样帧 2ch×2B=4B）；不足部分留零=静音。
            let raw = ring.pop(maxBytes: frames * 4)
            // 二审 B2：AudioBuffer 为 C 结构体、字段按 C 原名（mData）；stdlib Element 是值类型、下标直返。
            guard let lRaw = abl[0].mData, let rRaw = abl[1].mData else { return noErr }
            let lp = lRaw.assumingMemoryBound(to: Float.self)
            let rp = rRaw.assumingMemoryBound(to: Float.self)
            var off = 0
            for f in 0..<frames {
                var l: Float = 0
                var r: Float = 0
                if off + 3 < raw.count {
                    let lo = UInt16(raw[off]) | (UInt16(raw[off + 1]) << 8)
                    let ro = UInt16(raw[off + 2]) | (UInt16(raw[off + 3]) << 8)
                    l = Float(Int16(bitPattern: lo)) / 32768.0
                    r = Float(Int16(bitPattern: ro)) / 32768.0
                    off += 4
                }
                lp[f] = l
                rp[f] = r
            }
            return noErr
        }
        engine.attach(node)
        engine.connect(node, to: engine.mainMixerNode, format: fmt)
        engine.prepare()
        do {
            try engine.start()
        } catch {
            return "音频引擎启动失败：\(error.localizedDescription)"
        }
        self.engine = engine
        self.sourceNode = node
        isRunning = true
        return nil
    }

    /// 停止并释放（断开/关窗调用；主线程）。
    func stop() {
        guard isRunning else { return }
        engine?.stop()
        if let n = sourceNode {
            engine?.detach(n)
        }
        engine = nil
        sourceNode = nil
        ring.reset()
        isRunning = false
    }
}
