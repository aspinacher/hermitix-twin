// 居中卡片子窗口基建（P10 一期 §3.3 配对卡 / §3.4 设置模态面板共用）。
//
// 规范 §4 macOS 映射：配对=居中卡片（child window/sheet）。这里选 child window 方案：
// 无边框 NSWindow + canBecomeKey/canBecomeMain 覆写（否则收不到键盘输入），
// addChildWindow(ordered: .above) 挂到主窗、居中定位、圆角由 contentView.layer 画。
// 取舍记录：不用 sheet（sheet 贴顶滑入、非居中，且模态语义与「断开即确认」冲突）。
//
// 盲写注意：无边框窗口的键盘焦点与层级在真机首次验证项，见 README 首编检查清单第 12 条。
import AppKit

/// 无边框、可成为 key/main 的子窗口（配对卡/设置面板）。
final class ChildCardWindow: NSWindow {
    /// ESC = 取消（关闭卡片）。若首编发现 borderless 窗口上 cancelOperation 不触发，
    /// 以「取消/关闭」按钮兜底（README 首编检查清单第 12 条）。
    var onCancel: (() -> Void)?

    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { true }

    override func cancelOperation(_ sender: Any?) {
        onCancel?()
    }
}

enum CardBuilder {
    /// 建一张居中卡片子窗口：圆角 radius、底色 bg（surface 或 bg）、带阴影。
    /// 返回 (窗口, contentView)——contentView 已开 layer 并设好圆角/底色。
    static func make(width: CGFloat, height: CGFloat, radius: CGFloat,
                     bg: NSColor) -> (ChildCardWindow, NSView) {
        let win = ChildCardWindow(
            contentRect: NSRect(x: 0, y: 0, width: width, height: height),
            styleMask: [.borderless],
            backing: .buffered,
            defer: false)
        // 圆角卡片：窗口本身透明，圆角/底色画在 contentView.layer 上。
        win.isOpaque = false
        win.backgroundColor = .clear
        win.hasShadow = true
        // 关窗不自动释放（与主窗同纪律：windowWillClose 后仍可能被引用）。
        win.isReleasedWhenClosed = false
        let root = NSView(frame: NSRect(x: 0, y: 0, width: width, height: height))
        root.wantsLayer = true
        root.layer?.cornerRadius = radius
        root.layer?.masksToBounds = true
        root.layer?.backgroundColor = bg.cgColor
        win.contentView = root
        return (win, root)
    }

    /// 把卡片居中挂到父窗口（child window 随父窗移动/层级跟随）。
    static func attach(_ win: NSWindow, to parent: NSWindow) {
        let pf = parent.frame
        let size = win.frame.size
        win.setFrameOrigin(NSPoint(x: pf.midX - size.width / 2,
                                   y: pf.midY - size.height / 2))
        parent.addChildWindow(win, ordered: .above)
        win.makeKeyAndOrderFront(nil)
    }
}