// 输入采集 → InputDto → session.sendInput（v1：仅本窗口聚焦的本地事件）。
//
// 线程归属：NSEvent.addLocalMonitorForEvents 回调在**主线程**（AppKit 事件循环）；
// sendInput 为同步 FFI（DTO 序列化 + UDP 发送，微秒级），v1 逐事件直发不排队。
//
// v1 边界（任务书要求，注释留痕）：本地监控只采集本 App 窗口聚焦时的事件；
// 全局采集（CGEvent tap）+「辅助功能」权限授权为后续项，见 README 已知限制。
// 事件类型说明：任务书面列 keyDown/flagsChanged/mouseMoved/leftMouseDragged/
// scrollWheel；此处**追加** keyUp 与 mouseDown/mouseUp/rightMouseDragged——
// 没有 up 事件则按键/鼠标永远停在按下态，没有右键拖拽则右键菜单拖动丢失。

import AppKit

/// NSEvent → InputDto 映射器。会话引用经 updateSession 注入（控制器持有会话），
/// 监控回调只在 enabled 且有会话时转发；失败经 onSendFailure 回报控制器。
final class InputBridge {
    /// 修饰位掩码（model.rs:53-56）：0x01 CTRL / 0x02 ALT / 0x04 SHIFT / 0x08 WIN。
    private static let MOD_CTRL: UInt8 = 0x01
    private static let MOD_ALT: UInt8 = 0x02
    private static let MOD_SHIFT: UInt8 = 0x04
    private static let MOD_WIN: UInt8 = 0x08

    private var session: Session?
    private let videoView: () -> NSView?
    private let onSendFailure: (HermitixFfiError) -> Void
    private var monitors: [Any] = []
    private var enabled = false
    /// flagsChanged 去重：上次已上报的修饰掩码（避免重复发裸修饰事件）。
    private var lastMods: UInt8 = 0

    /// videoView/onSendFailure 闭包由控制器在**自身初始化完成后**传入（弱捕获 self），
    /// 会话经 updateSession 注入——init 期间不调用任何捕获闭包，避免半初始化访问。
    init(videoView: @escaping () -> NSView?,
         onSendFailure: @escaping (HermitixFfiError) -> Void) {
        self.videoView = videoView
        self.onSendFailure = onSendFailure
    }

    /// 会话变化时由控制器调用（connect 成功传会话 / 断开与关窗传 nil）。
    func updateSession(_ s: Session?) {
        self.session = s
        lastMods = 0
    }

    func setEnabled(_ on: Bool) {
        enabled = on
        lastMods = 0
    }

    /// 注册本地事件监控（幂等：重复调用先移除旧的）。
    func install() {
        remove()
        let mask: NSEvent.EventTypeMask = [
            .keyDown, .keyUp, .flagsChanged,
            .mouseMoved,
            .leftMouseDragged, .rightMouseDragged,
            .leftMouseDown, .leftMouseUp,
            .rightMouseDown, .rightMouseUp,
            .scrollWheel,
        ]
        let handler: (NSEvent) -> NSEvent? = { [weak self] event in
            self?.handle(event)
            return event // v1 不拦截本地事件（壳内控件仍可正常操作）
        }
        if let m = NSEvent.addLocalMonitorForEvents(matching: mask, handler: handler) {
            monitors.append(m)
        }
    }

    func remove() {
        for m in monitors {
            NSEvent.removeMonitor(m)
        }
        monitors.removeAll()
    }

    // MARK: - 事件分发（主线程）

    private func handle(_ event: NSEvent) {
        guard enabled, let session = session else { return }
        switch event.type {
        case .keyDown:
            sendKey(session, event, down: true)
        case .keyUp:
            sendKey(session, event, down: false)
        case .flagsChanged:
            sendBareModifiers(session, event)
        case .mouseMoved:
            sendMouseMove(session, event)
        case .leftMouseDragged, .rightMouseDragged:
            sendMouseMove(session, event)
        case .leftMouseDown:
            sendMouseButton(session, event, button: 0, down: true)
        case .leftMouseUp:
            sendMouseButton(session, event, button: 0, down: false)
        case .rightMouseDown:
            sendMouseButton(session, event, button: 1, down: true)
        case .rightMouseUp:
            sendMouseButton(session, event, button: 1, down: false)
        case .scrollWheel:
            sendScroll(session, event)
        default:
            break
        }
    }

    // MARK: - 键盘

    /// 键名表 = 主机侧 key_from_name 接受集（hermitix-input/src/lib.rs:389-472）。
    /// 表外按键不发（发了只会吃 Nack）；特殊键按 US ANSI 键码映射（见 README 检查清单）。
    private func protocolKeyName(for event: NSEvent) -> String? {
        switch event.keyCode {
        case 53: return "esc"
        case 48: return "tab"
        case 51: return "backspace"
        case 36, 76: return "enter"
        case 123: return "left"
        case 124: return "right"
        case 125: return "down"
        case 126: return "up"
        case 115: return "home"
        case 119: return "end"
        case 116: return "pageup"
        case 121: return "pagedown"
        case 117: return "delete"
        case 122: return "f1"
        case 120: return "f2"
        case 99: return "f3"
        case 118: return "f4"
        case 96: return "f5"
        case 97: return "f6"
        case 98: return "f7"
        case 100: return "f8"
        case 101: return "f9"
        case 109: return "f10"
        case 103: return "f11"
        case 111: return "f12"
        default:
            // 可打印字符：charactersIgnoringModifiers 取字符并小写（a-z/0-9 在主机表内；
            // 符号键主机表未收录——跳过，避免无谓 Nack）。
            guard let chars = event.charactersIgnoringModifiers,
                  chars.count == 1 else { return nil }
            // 二审 M1：空格是主机 key_from_name 接受集成员（lib.rs:427 "space"），
            // 原 allowed 集只有 a-z0-9 → 空格永远发不出（远程桌面高频键）。
            if chars == " " { return "space" }
            let lower = chars.lowercased()
            let allowed = Set("abcdefghijklmnopqrstuvwxyz0123456789")
            return allowed.contains(lower.first!) ? lower : nil
        }
    }

    private func sendKey(_ session: Session, _ event: NSEvent, down: Bool) {
        // 按键重复（长按）不发：主机侧 Down 已持有，重复 Down 无意义且刷 seq。
        if down, event.isARepeat { return }
        guard let keyName = protocolKeyName(for: event) else { return }
        let mods = modsMask(event.modifierFlags)
        if mods == 0 {
            // 无修饰：InputKind.key（协议 v1 即可，不经 v2 门）。
            send(session, InputDto(
                kind: .key, nx: 0, ny: 0, button: 0, down: down,
                dx: 0, dy: 0, key: keyName, mods: 0, phase: nil,
                touchId: 0, touchPhase: nil, pressure: 0))
        } else {
            // 带修饰：InputKind.chord（协议 v2 门由 transport 判定，旧对端回 Protocol 码，
            // 控制器经 onSendFailure 给一次性提示）。
            send(session, InputDto(
                kind: .chord, nx: 0, ny: 0, button: 0, down: down,
                dx: 0, dy: 0, key: keyName, mods: mods,
                phase: down ? .down : .up, touchId: 0, touchPhase: nil, pressure: 0))
        }
    }

    /// flagsChanged：裸修饰持/放（chord + key=nil，model.rs:151 语义）。
    private func sendBareModifiers(_ session: Session, _ event: NSEvent) {
        let mods = modsMask(event.modifierFlags)
        guard mods != lastMods else { return }
        let pressed = mods & ~lastMods
        let released = lastMods & ~mods
        lastMods = mods
        if pressed != 0 {
            send(session, InputDto(
                kind: .chord, nx: 0, ny: 0, button: 0, down: true,
                dx: 0, dy: 0, key: nil, mods: pressed, phase: .down,
                touchId: 0, touchPhase: nil, pressure: 0))
        }
        if released != 0 {
            send(session, InputDto(
                kind: .chord, nx: 0, ny: 0, button: 0, down: false,
                dx: 0, dy: 0, key: nil, mods: released, phase: .up,
                touchId: 0, touchPhase: nil, pressure: 0))
        }
    }

    private func modsMask(_ flags: NSEvent.ModifierFlags) -> UInt8 {
        var m: UInt8 = 0
        if flags.contains(.control) { m |= InputBridge.MOD_CTRL }
        if flags.contains(.option) { m |= InputBridge.MOD_ALT }
        if flags.contains(.shift) { m |= InputBridge.MOD_SHIFT }
        if flags.contains(.command) { m |= InputBridge.MOD_WIN }
        return m
    }

    // MARK: - 鼠标

    /// 窗口内坐标 → 视频显示区归一化 0.0-1.0（原点在左上，与主机屏幕约定一致；
    /// 方向假设见 README 首编检查清单）。视频区外的事件钳制到边界。
    private func normalizedCoords(_ event: NSEvent) -> (Float, Float)? {
        guard let view = videoView() else { return nil }
        let bounds = view.bounds
        guard bounds.width > 0, bounds.height > 0 else { return nil }
        // locationInWindow 原点在左下；convert 到视图坐标后翻转 y 得左上原点。
        let p = view.convert(event.locationInWindow, from: nil)
        var nx = Float(p.x / bounds.width)
        var ny = Float(1.0 - p.y / bounds.height)
        nx = min(max(nx, 0), 1)
        ny = min(max(ny, 0), 1)
        return (nx, ny)
    }

    private func sendMouseMove(_ session: Session, _ event: NSEvent) {
        guard let (nx, ny) = normalizedCoords(event) else { return }
        send(session, InputDto(
            kind: .mouseMove, nx: nx, ny: ny, button: 0, down: false,
            dx: 0, dy: 0, key: nil, mods: 0, phase: nil,
            touchId: 0, touchPhase: nil, pressure: 0))
    }

    private func sendMouseButton(_ session: Session, _ event: NSEvent,
                                 button: UInt8, down: Bool) {
        guard let (nx, ny) = normalizedCoords(event) else { return }
        // 先对齐光标位置再发按键（主机侧 MouseButton 不带坐标，Move 先行）。
        send(session, InputDto(
            kind: .mouseMove, nx: nx, ny: ny, button: 0, down: false,
            dx: 0, dy: 0, key: nil, mods: 0, phase: nil,
            touchId: 0, touchPhase: nil, pressure: 0))
        // button 口径：协议 0=左 1=右 2=中（model.rs:142）；本桥只映射左右两键。
        send(session, InputDto(
            kind: .mouseButton, nx: nx, ny: ny, button: button, down: down,
            dx: 0, dy: 0, key: nil, mods: 0, phase: nil,
            touchId: 0, touchPhase: nil, pressure: 0))
    }

    private func sendScroll(_ session: Session, _ event: NSEvent) {
        // scrollingDelta 以「格」计：macOS 滚轮事件 delta 常为 ±1；触控板为连续值，
        // 四舍五入到格（v1 近似；口径假设见 README 首编检查清单）。
        let dx = Int32(event.scrollingDeltaX.rounded())
        let dy = Int32(event.scrollingDeltaY.rounded())
        guard dx != 0 || dy != 0 else { return }
        send(session, InputDto(
            kind: .scroll, nx: 0, ny: 0, button: 0, down: false,
            dx: dx, dy: dy, key: nil, mods: 0, phase: nil,
            touchId: 0, touchPhase: nil, pressure: 0))
    }

    // MARK: - 发送

    private func send(_ session: Session, _ dto: InputDto) {
        do {
            _ = try session.sendInput(event: dto)
        } catch let error as HermitixFfiError {
            onSendFailure(error)
        } catch {
            // 非 FFI 错误（理论上不出现）：忽略，不打断用户。
        }
    }
}
