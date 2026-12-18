// 视频渲染：最新帧槽（latest-frame slot）+ 串行渲染队列 + 主线程显示。
//
// 线程模型（设计 docs/design/M3-T05-media-input-FFI.md §2.1 背压契约）：
// - submit() 在 Rust 分发线程同步执行：只做深拷贝 + 写槽 + 至多调度一次渲染，
//   从不等待、从不渲染——Rust 线程被阻塞会拖停整条分发管线（12s 看门狗兜底）；
// - renderPass() 在专属串行队列：BGRA→RGBA 字节交换 + CGImage 构造；
// - imageView.image 赋值 marshal 回主线程（AppKit 纪律）。
// 节流双保险：① 槽位丢旧留新（渲染跟不上时中间帧自然被覆盖）；
// ② 硬上限 ≤30fps（距上次显示 <33ms 的帧直接丢弃）。
// v1 渲染走 NSImageView（非 Metal）；高分辨率/高帧率升级项见 README 已知限制。
import AppKit

/// 一帧待渲染载荷（data 为深拷贝后的 BGRA8 像素）。
private struct VideoFramePayload {
    let frameId: UInt64
    let width: Int
    let height: Int
    let pixels: [UInt8]
}

final class VideoRenderer {
    private let lock = NSLock()
    private var pending: VideoFramePayload?
    private var renderScheduled = false
    private let renderQueue = DispatchQueue(label: "hermitix.shell.video.render", qos: .userInteractive)
    private let imageView: NSImageView
    private weak var placeholder: NSView?
    private var lastDisplayNS: UInt64 = 0
    /// 30fps 上限（纳秒）：设计 §2.1「壳不得阻塞」+ 任务书节流要求。
    private let minDisplayNS: UInt64 = 1_000_000_000 / 30
    // 统计采样（P10 一期·流化 overlay 统计行）：计数当前采样窗内已显示帧/字节。
    // Session 协议无统计方法（一期协议零改动）→ 壳显示侧自测（README 修订记录 D2）。
    private var sampleStartNS: UInt64 = 0
    private var sampleFrames = 0
    private var sampleBytes = 0

    init(imageView: NSImageView, placeholder: NSView?) {
        self.imageView = imageView
        self.placeholder = placeholder
    }

    /// 由 Rust 分发线程调用（MediaSink.onVideoFrame）。有界非阻塞。
    func submit(frameId: UInt64, width: UInt32, height: UInt32, data: Data) {
        let w = Int(width)
        let h = Int(height)
        guard w > 0, h > 0, data.count == w * h * 4 else { return }
        // 必须深拷贝：回调参数 Data 是 uniffi 对 Rust 缓冲的 bytesNoCopy 零拷贝视图
        //（生成代码 Data(rustBuffer:) 用 deallocator: .none），回调返回后缓冲即被释放。
        let pixels = [UInt8](data)
        lock.lock()
        pending = VideoFramePayload(frameId: frameId, width: w, height: h, pixels: pixels)
        let needSchedule = !renderScheduled
        renderScheduled = true
        lock.unlock()
        if needSchedule {
            renderQueue.async { [weak self] in self?.renderPass() }
        }
        // renderScheduled 已为 true 时：新帧已覆盖旧帧（丢旧留新），无需再调度。
    }

    private func renderPass() {
        lock.lock()
        let frame = pending
        pending = nil
        renderScheduled = false
        lock.unlock()
        guard let frame = frame else { return }
        let now = DispatchTime.now().uptimeNanoseconds
        if lastDisplayNS != 0, now &- lastDisplayNS < minDisplayNS {
            return // 30fps 上限：丢弃本帧（下一帧到达会重新触发调度）。
        }
        lastDisplayNS = now
        // 统计计数（已显示帧/字节）：NSLock 短临界区，与主线程 sampleStats 共享。
        lock.lock()
        sampleFrames += 1
        sampleBytes += frame.width * frame.height * 4
        lock.unlock()
        guard let cgImage = VideoRenderer.makeImage(from: frame) else { return }
        // NSImageView.image 只收 NSImage（CI 实测：CGImage 直接赋值报类型不匹配）——
        // 用 NSImage(cgImage:size:) 包装。size 取帧像素尺寸（1px=1pt）：保留真实宽高比、
        // 避免 .zero 退化尺寸（intrinsicContentSize 归零的边界行为）；实际显示尺寸由
        // NSImageView 的 .scaleProportionallyUpOrDown（ShellController.buildUI 设定）自适应。
        let image = NSImage(cgImage: cgImage,
                            size: NSSize(width: CGFloat(frame.width), height: CGFloat(frame.height)))
        DispatchQueue.main.async { [weak self] in
            guard let self = self else { return }
            self.placeholder?.isHidden = true
            self.imageView.image = image
        }
    }

    /// 断开/重连时清槽（已上屏的最后一帧保留展示）。
    func reset() {
        lock.lock()
        pending = nil
        // 统计窗随会话重置（重连后从 0 计）。
        sampleStartNS = 0
        sampleFrames = 0
        sampleBytes = 0
        lock.unlock()
    }

    /// 主线程采样：最近采样窗内的 fps 与字节率（B/s）；采样后计数清零。
    /// 口径 = 壳显示侧（30fps 上限丢弃与未达帧不计），非主机上报（README D2）。
    func sampleStats() -> (fps: Double, bytesPerSec: Double) {
        let now = DispatchTime.now().uptimeNanoseconds
        lock.lock()
        if sampleStartNS == 0 { sampleStartNS = now }
        let dt = Double(now &- sampleStartNS) / 1_000_000_000.0
        let f = sampleFrames
        let b = sampleBytes
        sampleStartNS = now
        sampleFrames = 0
        sampleBytes = 0
        lock.unlock()
        guard dt > 0.001 else { return (0, 0) }
        return (Double(f) / dt, Double(b) / dt)
    }

    /// 关窗清理：丢弃待渲染帧（渲染队列上可能残留的块为 fire-and-forget，无害）。
    func shutdown() {
        lock.lock()
        pending = nil
        renderScheduled = false
        lock.unlock()
    }

    /// BGRA8 → RGBA 字节交换 + CGImage 构造。
    ///
    /// 依据：CGImage 没有 BGRA 通道解释（bitmapInfo 的 alphaInfo 只描述 A 在首/尾/无，
    /// 通道序固定按色彩空间 R,G,B 读）；.last（RGBA 非预乘）+ deviceRGB 是最直接的
    /// 正确组合，故先做 B↔R 交换。UDL 明确对端为 BGRA8 非预乘（hermitix.udl:99）。
    /// 若首跑红蓝互换：说明实际对端是 RGBA，把交换段去掉即可（README 首编检查清单）。
    private static func makeImage(from frame: VideoFramePayload) -> CGImage? {
        let w = frame.width
        let h = frame.height
        let n = w * h * 4
        guard w > 0, h > 0, frame.pixels.count == n else { return nil }
        var px = frame.pixels
        var i = 0
        while i + 3 < n {
            let b = px[i]
            px[i] = px[i + 2]
            px[i + 2] = b
            i += 4
        }
        let rgba = Data(px)
        guard let provider = CGDataProvider(data: rgba as CFData) else { return nil }
        // CGColorSpaceCreateDeviceRGB() 的 Swift 导入为非可选 CGColorSpace（CI 实测：
        // guard-let 报 initializer for conditional binding must have Optional type）——
        // 设备 RGB 色彩空间恒可创建，直接取用，语义与原意图一致。
        let space = CGColorSpaceCreateDeviceRGB()
        return CGImage(
            width: w,
            height: h,
            bitsPerComponent: 8,
            bitsPerPixel: 32,
            bytesPerRow: w * 4,
            space: space,
            bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.last.rawValue),
            provider: provider,
            decode: nil,
            shouldInterpolate: false,
            intent: CGColorRenderingIntent.defaultIntent
        )
    }
}
