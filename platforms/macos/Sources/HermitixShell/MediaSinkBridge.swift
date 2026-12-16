// MediaSink（UDL callback interface）的壳实现。
// 协议签名逐一对齐 bindings/swift/hermitix.swift 生成物（protocol MediaSink）：
//   onVideoFrame(frameId: UInt64, width: UInt32, height: UInt32, data: Data)
//   onVideoError(code: UInt16, message: String)
//   onAudioFrame(seq: UInt64, pcm: Data)
//   onInputNack(seq: UInt32, reason: String, code: UInt16)
//   onSessionLost(code: UInt16, message: String)
//
// 线程纪律（设计 §2.1 背压契约）：全部 5 个回调在 Rust 管线线程同步触发，
// 本类只做有界非阻塞工作：
// - 视频：深拷贝 → 最新帧槽（VideoRenderer.submit）；
// - 音频：深拷贝 → 环形缓冲（AudioRing.push，经 AudioOutput.submit）；
// - 状态类（错误/Nack/lost）：DispatchQueue.main.async 转主线程，绝不等待。
import Foundation

final class ShellMediaSink: MediaSink {
    private let renderer: VideoRenderer
    private let audio: AudioOutput
    /// 下面两个闭包均已被本类 marshal 到主线程后调用。
    private let statusHandler: (String) -> Void
    private let lostHandler: (UInt16, String) -> Void

    init(renderer: VideoRenderer,
         audio: AudioOutput,
         statusHandler: @escaping (String) -> Void,
         lostHandler: @escaping (UInt16, String) -> Void) {
        self.renderer = renderer
        self.audio = audio
        self.statusHandler = statusHandler
        self.lostHandler = lostHandler
    }

    // MARK: - MediaSink（生成协议，签名对照 hermitix.swift:1683-1710）

    func onVideoFrame(frameId: UInt64, width: UInt32, height: UInt32, data: Data) {
        renderer.submit(frameId: frameId, width: width, height: height, data: data)
    }

    func onVideoError(code: UInt16, message: String) {
        // 非致命（丢帧不拆会话）：状态行非模态提示。
        let text = "视频非致命错误（0x\(ErrorText.hex(code))）：\(message)"
        DispatchQueue.main.async { [weak self] in self?.statusHandler(text) }
    }

    func onAudioFrame(seq: UInt64, pcm: Data) {
        audio.submit(pcm: pcm)
    }

    func onInputNack(seq: UInt32, reason: String, code: UInt16) {
        // 主机输入回执失败：非模态提示（设计 §2.3 / model.rs Nack 注释：3 秒级提示）。
        let text = "主机拒绝输入 seq=\(seq)（0x\(ErrorText.hex(code))）：\(reason)"
        DispatchQueue.main.async { [weak self] in self?.statusHandler(text) }
    }

    func onSessionLost(code: UInt16, message: String) {
        // 会话终断：v1 不自动重连（壳驱动语义，设计 §2.1/O2）——转主线程提示。
        DispatchQueue.main.async { [weak self] in self?.lostHandler(code, message) }
    }
}

// MediaSink 协议要求 Sendable（生成协议声明 AnyObject, Sendable）。本类全部可变状态
// 都在 NSLock/串行队列/主线程闭包之后，跨线程共享安全，故 @unchecked 声明。
extension ShellMediaSink: @unchecked Sendable {}
