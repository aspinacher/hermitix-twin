// 流化 Overlay（P10 §3.2 + v2 修订）：顶=主机名+会话统计（fps/字节率/epoch 小字半透；
// v2 §3.2：统计行默认隐藏，设置面板「显示统计」开关控制，状态经 UserDefaults 持久化），
// 底=断开（danger 幽灵按钮）+设置 gear；底纹=bg 88% 不透明上下渐变（CAGradientLayer）。
// 鼠标移动/触摸显示、3s 自动隐藏：显隐触发 = 视频容器与本视图各自的 NSTrackingArea
// → onPresence → 控制器调 touch()（显示 + 重置隐藏计时）。动效克制：0.12s 淡入淡出。
//
// 取舍记录：退出流化 = 本 overlay 的断开按钮（即确认、不再二次弹窗，§3.2 后半句）；
// ESC 不绑退出——esc 在主机键表内（InputBridge 已回传），绑定会砍掉远程 ESC 输入，
// 违反「输入采集零删减」硬约束（README 修订记录 D1）。
// 盲写注意：CAGradientLayer 方向按 CALayer 单位坐标 y-up 假设（上深下透明 = 
// startPoint(0.5,1)→endPoint(0.5,0)）；若首跑渐变反向，交换两点坐标即可
//（README 首编检查清单第 14 条）。
import AppKit

final class StreamingOverlay: NSView {
    var onDisconnect: (() -> Void)?
    var onOpenSettings: (() -> Void)?
    /// 任一鼠标活动（本视图或视频容器触发）：显示 + 重置 3s 隐藏计时。
    var onPresence: (() -> Void)?

    private let hostLabel = NSTextField(labelWithString: "")
    private let statsLabel = NSTextField(labelWithString: "")
    private let disconnectButton = NSButton(title: "断开", target: nil, action: nil)
    private let settingsButton = NSButton(title: "⚙ 设置", target: nil, action: nil)
    private let topScrim = CAGradientLayer()
    private let bottomScrim = CAGradientLayer()
    private var trackingArea: NSTrackingArea?
    private var hideTimer: Timer?
    /// v2 §3.2：统计行可见性（默认隐藏；设置面板「显示统计」开关，持久化在控制器）。private(set) 供 present 回显。
    private(set) var statsVisible = false

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        wantsLayer = true

        // 底纹：bg 88% 不透明、向内容器方向渐隐（§3.2）。
        let scrimTop = Theme.bg.withAlphaComponent(0.88).cgColor
        topScrim.colors = [scrimTop, NSColor.clear.cgColor]
        topScrim.startPoint = CGPoint(x: 0.5, y: 1)
        topScrim.endPoint = CGPoint(x: 0.5, y: 0)
        layer?.addSublayer(topScrim)
        bottomScrim.colors = [scrimTop, NSColor.clear.cgColor]
        bottomScrim.startPoint = CGPoint(x: 0.5, y: 0)
        bottomScrim.endPoint = CGPoint(x: 0.5, y: 1)
        layer?.addSublayer(bottomScrim)

        hostLabel.font = Theme.cardTitle()
        hostLabel.textColor = Theme.text
        hostLabel.lineBreakMode = .byTruncatingTail
        addSubview(hostLabel)

        statsLabel.font = Theme.caption()
        statsLabel.textColor = Theme.text2.withAlphaComponent(0.85)
        statsLabel.lineBreakMode = .byTruncatingTail
        statsLabel.isHidden = !statsVisible   // v2 §3.2：默认隐藏（开关在设置面板）。
        addSubview(statsLabel)

        configureGhost(disconnectButton, text: "断开", color: Theme.danger)
        configureGhost(settingsButton, text: "⚙ 设置", color: Theme.text)
        disconnectButton.target = self
        disconnectButton.action = #selector(disconnectTapped)
        settingsButton.target = self
        settingsButton.action = #selector(settingsTapped)
        addSubview(disconnectButton)
        addSubview(settingsButton)

        reposition()
        // 初始隐藏：连接成功时控制器 touch() 才显示。
        isHidden = true
        alphaValue = 0
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    /// 幽灵按钮（§3.2 danger 幽灵按钮口径）：无边框 + 着色标题（text 显式传入——
    /// v3：applyTheme 重着色复用，不读回 .title）。
    private func configureGhost(_ b: NSButton, text: String, color: NSColor) {
        b.isBordered = false
        b.bezelStyle = .regularSquare
        let attrs: [NSAttributedString.Key: Any] = [
            .foregroundColor: color,
            .font: NSFont.systemFont(ofSize: 13, weight: .medium),
        ]
        b.attributedTitle = NSAttributedString(string: text, attributes: attrs)
    }

    /// v3 双板：主题切换后重着色（控制器 Theme.onChange → applyTheme 调用）。
    func applyTheme() {
        let scrim = Theme.bg.withAlphaComponent(0.88).cgColor
        topScrim.colors = [scrim, NSColor.clear.cgColor]
        bottomScrim.colors = [scrim, NSColor.clear.cgColor]
        hostLabel.textColor = Theme.text
        statsLabel.textColor = Theme.text2.withAlphaComponent(0.85)
        configureGhost(disconnectButton, text: "断开", color: Theme.danger)
        configureGhost(settingsButton, text: "⚙ 设置", color: Theme.text)
    }

    // MARK: - 显隐（鼠标活动触发，3s 自隐）

    /// 鼠标活动：显示 overlay 并重置 3s 自动隐藏计时（§3.2）。
    func touch() {
        reveal()
        hideTimer?.invalidate()
        hideTimer = Timer.scheduledTimer(withTimeInterval: 3.0, repeats: false) { [weak self] _ in
            self?.conceal()
        }
    }

    func reveal() {
        isHidden = false
        NSAnimationContext.runAnimationGroup { ctx in
            ctx.duration = 0.12
            self.animator().alphaValue = 1
        }
    }

    func conceal() {
        NSAnimationContext.runAnimationGroup({ ctx in
            ctx.duration = 0.12
            self.animator().alphaValue = 0
        }, completionHandler: { [weak self] in
            guard let self = self, self.alphaValue < 0.05 else { return }
            self.isHidden = true
        })
    }

    // MARK: - 内容更新

    func setHost(_ text: String) {
        hostLabel.stringValue = text
        reposition()
    }

    func updateStats(_ text: String) {
        statsLabel.stringValue = text
    }

    /// v2 §3.2：统计行显隐（设置面板「显示统计」开关调用；状态持久化在控制器 UserDefaults）。
    func setStatsVisible(_ visible: Bool) {
        statsVisible = visible
        statsLabel.isHidden = !visible
    }

    // MARK: - 布局

    override func resizeSubviews(withOldSize oldSize: NSSize) {
        super.resizeSubviews(withOldSize: oldSize)
        reposition()
    }

    private func reposition() {
        let w = bounds.width
        let h = bounds.height
        let scrimH: CGFloat = 96
        topScrim.frame = NSRect(x: 0, y: h - scrimH, width: w, height: scrimH)
        bottomScrim.frame = NSRect(x: 0, y: 0, width: w, height: scrimH)
        let hostW = min(max(hostLabel.intrinsicContentSize.width, 80), max(w - 40, 80))
        hostLabel.frame = NSRect(x: 20, y: h - 46, width: hostW, height: 20)
        statsLabel.frame = NSRect(x: 20, y: h - 68, width: max(w - 40, 40), height: 16)
        disconnectButton.frame = NSRect(x: 20, y: 18, width: 96, height: 28)
        settingsButton.frame = NSRect(x: w - 20 - 96, y: 18, width: 96, height: 28)
    }

    // MARK: - 命中测试（隐藏/全透明时不拦截点击——否则 overlay 会挡视频区输入）

    override func hitTest(_ point: NSPoint) -> NSView? {
        if isHidden || alphaValue < 0.05 { return nil }
        return super.hitTest(point)
    }

    // MARK: - 鼠标追踪（overlay 自身区域内的活动也维持可见）

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let t = trackingArea { removeTrackingArea(t) }
        let t = NSTrackingArea(rect: bounds,
                               options: [.mouseEnteredAndExited, .mouseMoved, .activeAlways],
                               owner: self, userInfo: nil)
        trackingArea = t
        addTrackingArea(t)
    }

    override func mouseEntered(with event: NSEvent) { onPresence?() }
    override func mouseMoved(with event: NSEvent) { onPresence?() }

    @objc private func disconnectTapped() { onDisconnect?() }
    @objc private func settingsTapped() { onOpenSettings?() }
}