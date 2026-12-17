// AppTile 应用网格（P10 二期②e；规范 v2 §3.0 两级导航 / §3.1 AppTile 形态）。
//
// 构成：AppTileView（单磁贴）+ AppGridView（自适应网格容器）+ AppGridPage（页面容器：
// 主机标签 + 断开幽灵钮 + 加载提示 + 滚动网格）。形态循 HostTileView 模式（自定义 NSView
// + CALayer，不用系统列表控件）：v1 磁贴 = 首字母占位砖（Theme.accentDim 底 + 大首字）
// + 名称下方（§3.1 无图形态；远程封面 = 待验证 V1 + artwork 传输协议缺 → backlog；
// 运行点 = AppEntry 无 running 字段 → backlog）。色板只引用 Theme.*，零硬编码。
//
// 桌面磁贴常置首位：id = hermitix_core::CAPTURE_TARGET_DESKTOP（crates/hermitix-core/
// src/model.rs:302 = "desktop"；主机侧视为幂等切换回桌面采集，hostcmd.rs:87-90）。
// 该常量未经绑定导出 → 壳内镜像字面量（改动须与 core 同步）。
import AppKit

/// 桌面保留 id（镜像 hermitix_core::CAPTURE_TARGET_DESKTOP，勿与 core 失配）。
let kAppGridDesktopID = "desktop"
/// 桌面磁贴显示名。
let kAppGridDesktopName = "桌面"

/// 单磁贴：首字母占位砖（accent-dim 底 + 大首字，radius 14）+ 名称下方；
/// hover = 2px accent 描边（§3.1 HostTile 同族反馈）。单击 = 启动（无双击层语义，
/// clickCount>=2 忽略——双击的第二击不重复触发启动）。
final class AppTileView: NSView {
    let appID: String
    var onTap: ((String) -> Void)?

    private let brickView = NSView()
    private let initialLabel = NSTextField(labelWithString: "")
    private let nameLabel = NSTextField(labelWithString: "")
    private var trackingArea: NSTrackingArea?
    private var hovering = false

    init(appID: String, name: String) {
        self.appID = appID
        super.init(frame: NSRect(x: 0, y: 0, width: 180, height: 140))
        // 首字母：名首字符（CJK 名天然取汉字；uppercased 对 CJK 为 no-op）。
        let initial = name.first.map { String($0).uppercased() } ?? "?"
        initialLabel.stringValue = initial
        initialLabel.font = NSFont.systemFont(ofSize: 34, weight: .semibold)
        initialLabel.textColor = Theme.text
        initialLabel.alignment = .center
        initialLabel.isSelectable = false
        brickView.wantsLayer = true
        brickView.layer?.cornerRadius = 14
        brickView.layer?.backgroundColor = Theme.accentDim.cgColor
        brickView.addSubview(initialLabel)
        addSubview(brickView)
        nameLabel.font = Theme.cardTitle()
        nameLabel.textColor = Theme.text
        nameLabel.alignment = .center
        nameLabel.lineBreakMode = .byTruncatingTail
        nameLabel.stringValue = name
        addSubview(nameLabel)
        relayout()
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    /// 网格设置 frame 后显式重排（盲写保守：不依赖 layout 回调时机，循 HostTileView）。
    func relayout() {
        let w = bounds.width
        let h = bounds.height
        let nameH: CGFloat = 30
        let gapBN: CGFloat = 6
        let brickH = max(40, h - nameH - gapBN)
        brickView.frame = NSRect(x: 0, y: nameH + gapBN, width: w, height: brickH)
        // 首字垂直居中于砖：固定行高 40（34pt semibold 单行），砖高不足则贴顶。
        let initH: CGFloat = min(40, brickH)
        initialLabel.frame = NSRect(x: 0, y: (brickH - initH) / 2, width: w, height: initH)
        nameLabel.frame = NSRect(x: 0, y: 0, width: w, height: nameH)
        updateStyle()
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let t = trackingArea { removeTrackingArea(t) }
        let t = NSTrackingArea(rect: brickView.frame,
                               options: [.mouseEnteredAndExited, .activeInKeyWindow],
                               owner: self, userInfo: nil)
        trackingArea = t
        addTrackingArea(t)
    }

    override func mouseEntered(with event: NSEvent) { hovering = true; updateStyle() }
    override func mouseExited(with event: NSEvent) { hovering = false; updateStyle() }

    override func mouseDown(with event: NSEvent) {
        guard event.clickCount < 2 else { return } // 双击第二击不重复启动（无双击语义）。
        onTap?(appID)
    }

    private func updateStyle() {
        brickView.layer?.borderWidth = hovering ? 2 : 0
        brickView.layer?.borderColor = hovering ? Theme.accent.cgColor : NSColor.clear.cgColor
    }

    /// v3 双板：主题切换后重着色（网格 applyTheme 调用）。
    func applyTheme() {
        brickView.layer?.backgroundColor = Theme.accentDim.cgColor
        initialLabel.textColor = Theme.text
        nameLabel.textColor = Theme.text
        updateStyle()
    }
}

/// 应用网格容器（§3.1）：列数自适应 2-6、间距 14（规范区间 12-16，与 HostGridView
/// 同值）、「桌面」磁贴常置首位。砖高随列宽按比例（横版 0.58，V1 默认形态待真机校准）。
final class AppGridView: NSView {
    var onTap: ((String) -> Void)?

    private var tiles: [AppTileView] = []
    private var lastApps: [AppEntry] = []
    private var lastViewportH: CGFloat = 0
    private var lastWidth: CGFloat = 0

    private let gap: CGFloat = 14
    private let minTileW: CGFloat = 180
    private let nameBandH: CGFloat = 36 // 名称带 30 + 砖-名间距 6

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    /// 全量重建磁贴（目录到达/窗口改尺寸调用）。桌面磁贴恒首位。
    /// width 由调用方（AppGridPage.bounds.width）显式传入——self.bounds 在首载/改尺寸
    /// 时机可能是旧值或初始 frame（100），不可作列宽依据。
    func reload(apps: [AppEntry], width: CGFloat, viewportHeight: CGFloat) {
        lastApps = apps
        lastViewportH = viewportHeight
        lastWidth = width
        for t in tiles { t.removeFromSuperview() }
        tiles.removeAll()
        let entries: [(id: String, name: String)] =
            [(id: kAppGridDesktopID, name: kAppGridDesktopName)]
            + apps.map { (id: $0.id, name: $0.name) }
        let w = max(width, 240)
        var cols = Int((w + gap) / (minTileW + gap))
        cols = max(2, min(6, cols))
        let tileW = (w - gap * 2 - gap * CGFloat(cols - 1)) / CGFloat(cols)
        let brickH = max(40, (tileW * 0.58).rounded())
        let tileH = brickH + nameBandH
        let rows = (entries.count + cols - 1) / cols
        let docH = max(viewportHeight, gap * 2 + CGFloat(rows) * tileH + CGFloat(rows - 1) * gap)
        frame = NSRect(x: 0, y: 0, width: w, height: docH)
        for (i, e) in entries.enumerated() {
            let row = i / cols
            let col = i % cols
            let tile = AppTileView(appID: e.id, name: e.name)
            tile.frame = NSRect(x: gap + CGFloat(col) * (tileW + gap),
                                y: docH - gap - CGFloat(row + 1) * tileH - CGFloat(row) * gap,
                                width: tileW, height: tileH)
            tile.relayout()
            tile.onTap = onTap
            addSubview(tile)
            tiles.append(tile)
        }
    }

    /// 窗口改尺寸重排（AppGridPage.resizeSubviews 触发；无轮询兜底，故须自排）。
    func relayoutIfPossible(width: CGFloat) {
        guard lastViewportH > 0, width > 0 else { return }
        reload(apps: lastApps, width: width, viewportHeight: lastViewportH)
    }

    /// v3 双板：主题切换后重着色磁贴。
    func applyTheme() {
        for t in tiles { t.applyTheme() }
    }
}

/// 网格页容器（连接后、流化前的中间页）：顶部主机标签 + 加载提示 + 断开幽灵钮（danger，
/// D8 断开入口零删减口径延伸到网格页）+ 滚动网格。页面显隐由 ShellController 编排。
final class AppGridPage: NSView {
    var onTileTap: ((String) -> Void)?
    var onDisconnect: (() -> Void)?

    private let hostLabel = NSTextField(labelWithString: "")
    private let loadingLabel = NSTextField(labelWithString: "")
    private let disconnectButton = NSButton(title: "断开", target: nil, action: nil)
    private let scroll = NSScrollView()
    private let grid = AppGridView(frame: NSRect(x: 0, y: 0, width: 100, height: 40))
    private let headerH: CGFloat = 56

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        hostLabel.font = Theme.cardTitle()
        hostLabel.textColor = Theme.text
        hostLabel.lineBreakMode = .byTruncatingTail
        addSubview(hostLabel)
        loadingLabel.font = Theme.caption()
        loadingLabel.textColor = Theme.text2
        loadingLabel.alignment = .center
        loadingLabel.isHidden = true
        addSubview(loadingLabel)
        // 断开 = danger 幽灵钮（StreamingOverlay configureGhost 同口径）。
        disconnectButton.isBordered = false
        disconnectButton.bezelStyle = .regularSquare
        disconnectButton.attributedTitle = NSAttributedString(
            string: "断开",
            attributes: [.foregroundColor: Theme.danger,
                         .font: NSFont.systemFont(ofSize: 13, weight: .medium)])
        disconnectButton.target = self
        disconnectButton.action = #selector(disconnectTapped)
        addSubview(disconnectButton)
        scroll.documentView = grid
        scroll.hasVerticalScroller = true
        scroll.borderType = .noBorder
        scroll.drawsBackground = false
        scroll.autoresizingMask = [.width, .height]
        grid.onTap = { [weak self] id in self?.onTileTap?(id) }
        addSubview(scroll)
        reposition()
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    /// 顶栏主机文案（与 overlay.setHost 同源话术）。
    func setHost(_ text: String) {
        hostLabel.stringValue = text
        reposition()
    }

    /// 目录加载提示（nil = 隐藏）。加载期间网格仅桌面磁贴可见。
    func setLoading(_ text: String?) {
        if let text = text {
            loadingLabel.stringValue = text
            loadingLabel.isHidden = false
        } else {
            loadingLabel.isHidden = true
        }
        reposition()
    }

    func reload(apps: [AppEntry]) {
        grid.reload(apps: apps,
                    width: bounds.width,
                    viewportHeight: scroll.contentView.bounds.height)
    }

    /// 会话断开/目录未加载时清网格（下次连接重新查询）。
    func reset() {
        grid.reload(apps: [],
                    width: bounds.width,
                    viewportHeight: max(scroll.contentView.bounds.height, 80))
        setLoading(nil)
    }

    /// v3 双板：主题切换后重着色页面 chrome（标签/幽灵钮/网格；跟随系统期外观代理可达）。
    func applyTheme() {
        hostLabel.textColor = Theme.text
        loadingLabel.textColor = Theme.text2
        disconnectButton.attributedTitle = NSAttributedString(
            string: "断开",
            attributes: [.foregroundColor: Theme.danger,
                         .font: NSFont.systemFont(ofSize: 13, weight: .medium)])
        grid.applyTheme()
    }

    override func resizeSubviews(withOldSize oldSize: NSSize) {
        super.resizeSubviews(withOldSize: oldSize)
        reposition()
        // 网格无轮询兜底：窗口改尺寸自重排（宽度取页面新 bounds——clip view 宽度时机不稳）。
        grid.relayoutIfPossible(width: bounds.width)
    }

    private func reposition() {
        let w = bounds.width
        hostLabel.frame = NSRect(x: 20, y: headerH / 2 - 10, width: w * 0.5, height: 20)
        loadingLabel.frame = NSRect(x: w * 0.25, y: headerH / 2 - 9, width: w * 0.5, height: 18)
        disconnectButton.frame = NSRect(x: w - 20 - 64, y: headerH / 2 - 14, width: 64, height: 28)
        disconnectButton.autoresizingMask = [.minXMargin]
        scroll.frame = NSRect(x: 0, y: 0, width: w, height: bounds.height - headerH)
    }

    @objc private func disconnectTapped() { onDisconnect?() }
}