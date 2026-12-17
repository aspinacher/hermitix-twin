// 配对居中卡片（P10 一期 §3.3）：surface 底、radius 16、宽 340（≤360）。
// 内容：标题「输入配对码」+ 主机名 + 6 位等宽输入框 + 确认（accent 默认按钮）/取消；
// 错误 = 卡内 danger 小字，不用系统弹窗（§3.5）。
//
// 取舍记录（README 修订记录 D3）：§3.3「自动前移」暗示 6 格输入框；盲写纪律下选
// 单框 + ASCII 数字过滤（最多 6 位）+ Enter 提交——焦点管理失败模式更少，
// 校验语义与二审 MINOR#3（ad5bf0d）完全一致：count==6 且全 ASCII 数字。
// 盲写注意：placeholderAttributedString（12+）+ .kern 字距（§2「加字距」）——
// 编译不过退化为 placeholderString（README 首编检查清单第 16 条）。
import AppKit

final class PairingCard: NSObject, NSTextFieldDelegate {
    private let window: ChildCardWindow
    private let content: NSView
    private let hostLine: NSTextField
    private let pinField: NSTextField
    private let errorLabel: NSTextField

    /// 确认回调（pin 已通过 6 位 ASCII 数字校验）；卡片由控制器负责 dismiss。
    var onConfirm: ((String) -> Void)?
    var onCancel: (() -> Void)?

    private let cardW: CGFloat = 340
    private let cardH: CGFloat = 280

    override init() {
        (window, content) = CardBuilder.make(width: 340, height: 280, radius: 16,
                                             bg: Theme.surface)
        hostLine = NSTextField(labelWithString: "")
        pinField = NSTextField(frame: NSRect(x: 24, y: 140, width: 292, height: 44))
        errorLabel = NSTextField(labelWithString: "")
        super.init()

        let title = NSTextField(labelWithString: "输入配对码")
        title.font = Theme.panelTitle()
        title.textColor = Theme.text
        title.frame = NSRect(x: 24, y: cardH - 24 - 22, width: 292, height: 22)
        content.addSubview(title)

        hostLine.font = Theme.caption()
        hostLine.textColor = Theme.text2
        hostLine.lineBreakMode = .byTruncatingTail
        hostLine.frame = NSRect(x: 24, y: cardH - 24 - 22 - 8 - 16, width: 292, height: 16)
        content.addSubview(hostLine)

        pinField.font = Theme.pinFont()
        pinField.alignment = .center
        pinField.delegate = self
        pinField.target = self
        pinField.action = #selector(confirmTapped)
        // §2「加字距」：kern=6；placeholderAttributedString 为 macOS 12+ API。
        pinField.placeholderAttributedString = NSAttributedString(
            string: "6 位数字",
            attributes: [.foregroundColor: Theme.text2, .font: Theme.pinFont(), .kern: 6])
        content.addSubview(pinField)

        errorLabel.font = Theme.caption()
        errorLabel.textColor = Theme.danger
        errorLabel.lineBreakMode = .byTruncatingTail
        errorLabel.isHidden = true
        errorLabel.frame = NSRect(x: 24, y: 112, width: 292, height: 16)
        content.addSubview(errorLabel)

        let cancel = NSButton(title: "取消", target: self, action: #selector(cancelTapped))
        cancel.bezelStyle = .rounded
        cancel.frame = NSRect(x: 24, y: 24, width: 100, height: 32)
        content.addSubview(cancel)

        let confirm = NSButton(title: "确认", target: self, action: #selector(confirmTapped))
        confirm.bezelStyle = .rounded
        // 默认按钮 = 系统 accent 色调（强制 app accent 无稳定公开 API，README D4）。
        confirm.keyEquivalent = "\r"
        confirm.frame = NSRect(x: cardW - 24 - 100, y: 24, width: 100, height: 32)
        content.addSubview(confirm)

        // ESC = 取消（borderless 窗口 cancelOperation；按钮兜底）。
        window.onCancel = { [weak self] in self?.cancelTapped(nil) }
    }

    /// 挂到主窗居中显示并聚焦输入框。
    func present(over parent: NSWindow, hostName: String, hostAddr: String) {
        hostLine.stringValue = "主机：\(hostName)（\(hostAddr)）"
        pinField.stringValue = ""
        errorLabel.isHidden = true
        CardBuilder.attach(window, to: parent)
        window.makeFirstResponder(pinField)
    }

    func dismiss() {
        if let p = window.parent {
            p.removeChildWindow(window)
        }
        window.orderOut(nil)
    }

    // MARK: - 输入过滤（只收 ASCII 数字，最多 6 位；校验仍走 confirmTapped 原语义）

    func controlTextDidChange(_ notification: Notification) {
        guard (notification.object as? NSTextField) === pinField else { return }
        let filtered = String(pinField.stringValue
            .filter { $0.isNumber && $0.isASCII }
            .prefix(6))
        if filtered != pinField.stringValue {
            pinField.stringValue = filtered
        }
    }

    @objc private func confirmTapped(_ sender: Any?) {
        let pin = pinField.stringValue
        // 二审 MINOR#3 语义保留：只收 ASCII 数字（½/全角５会被主机 InvalidArgument 拒）。
        guard pin.count == 6, pin.allSatisfy({ $0.isNumber && $0.isASCII }) else {
            // 循鸿蒙 demo：6 位数字校验（无 PIN 模式需改此处，见 README）。
            errorLabel.stringValue = "请输入主机界面展示的 6 位数字配对码"
            errorLabel.isHidden = false
            return
        }
        errorLabel.isHidden = true
        onConfirm?(pin)
    }

    @objc private func cancelTapped(_ sender: Any?) {
        onCancel?()
    }
}