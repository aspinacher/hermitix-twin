// HostTile + 自适应磁贴网格（P10 一期 §3.1；规范 = docs/design/UI-moonlight-style.md）。
//
// HostTile：surface 底 + 圆角 14 + 状态点（success=在线 / accent=已连接 / text2=离线）
// + 主机名（卡片标题级 15 medium）+ 地址小字（text2 11.5）；hover/选中 = elevated 底
// + 2px accent 描边。自定义 NSView + CALayer（§4 macOS 映射），不用系统列表控件。
// 状态点口径：listHosts 返回的都是 mDNS 发现结果，故实际只有 online/connected 两态；
// offline(text2) 为预留（DeviceEntry.paired 当前恒 false，见生成物 :838 注释）。
// HostGridView：列数自适应 2-6、间距 14、磁贴宽度拉伸填满；作 NSScrollView 的
// documentView（autoresizing 随 clip view 宽度）。v1 不做窗口改尺寸即时重排——
// 3s 轮询 reload 兼作兜底（README 修订记录已记录该取舍）。
import AppKit

final class HostTileView: NSView {
    enum State { case online, connected, offline }

    let hostID: String
    var onTap: ((String) -> Void)?
    var onDoubleTap: ((String) -> Void)?

    private let nameLabel = NSTextField(labelWithString: "")
    private let addrLabel = NSTextField(labelWithString: "")
    private let dotView = NSView()
    private var trackingArea: NSTrackingArea?
    private var hovering = false

    var isSelected = false {
        didSet { if isSelected != oldValue { updateStyle() } }
    }
    var state: State = .online {
        didSet { if state != oldValue { updateDot() } }
    }

    init(host: DeviceEntry, isSelected: Bool, state: State) {
        hostID = host.id
        nameLabel.stringValue = host.name
        addrLabel.stringValue = host.addr
        super.init(frame: NSRect(x: 0, y: 0, width: 220, height: 120))
        wantsLayer = true
        layer?.cornerRadius = 14

        nameLabel.font = Theme.cardTitle()
        nameLabel.textColor = Theme.text
        nameLabel.alignment = .center
        nameLabel.lineBreakMode = .byTruncatingTail
        addSubview(nameLabel)

        addrLabel.font = Theme.caption()
        addrLabel.textColor = Theme.text2
        addrLabel.alignment = .center
        addrLabel.lineBreakMode = .byTruncatingTail
        addSubview(addrLabel)

        dotView.wantsLayer = true
        dotView.layer?.cornerRadius = 4
        addSubview(dotView)

        self.isSelected = isSelected
        self.state = state
        relayout()
        // init 内属性 didSet 不触发：状态点颜色必须显式上（否则初始透明不可见）。
        updateDot()
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    /// 网格设置 frame 后显式调用重排子视图（盲写保守：不依赖 layout 回调时机）。
    func relayout() {
        let w = bounds.width
        let h = bounds.height
        let dotSize: CGFloat = 8
        dotView.frame = NSRect(x: w - dotSize - 12, y: h - dotSize - 12,
                               width: dotSize, height: dotSize)
        nameLabel.frame = NSRect(x: 12, y: h * 0.52, width: w - 24, height: 20)
        addrLabel.frame = NSRect(x: 12, y: h * 0.52 - 22, width: w - 24, height: 16)
        updateStyle()
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let t = trackingArea { removeTrackingArea(t) }
        let t = NSTrackingArea(rect: bounds,
                               options: [.mouseEnteredAndExited, .activeInKeyWindow],
                               owner: self, userInfo: nil)
        trackingArea = t
        addTrackingArea(t)
    }

    override func mouseEntered(with event: NSEvent) {
        hovering = true
        updateStyle()
    }

    override func mouseExited(with event: NSEvent) {
        hovering = false
        updateStyle()
    }

    override func mouseDown(with event: NSEvent) {
        // 单击=选中；双击=选中+开配对卡。双击系统会先发一次单击——选中幂等，无副作用。
        if event.clickCount >= 2 {
            onDoubleTap?(hostID)
        } else {
            onTap?(hostID)
        }
    }

    private func updateStyle() {
        let active = isSelected || hovering
        layer?.backgroundColor = (active ? Theme.elevated : Theme.surface).cgColor
        layer?.borderWidth = active ? 2 : 0
        layer?.borderColor = active ? Theme.accent.cgColor : NSColor.clear.cgColor
    }

    private func updateDot() {
        let color: NSColor
        switch state {
        case .online: color = Theme.success
        case .connected: color = Theme.accent
        case .offline: color = Theme.text2
        }
        dotView.layer?.backgroundColor = color.cgColor
    }

    /// v3 双板：主题切换后重着色（网格 applyTheme 调用）。
    func applyTheme() {
        updateStyle()
        updateDot()
    }
}

/// 磁贴网格容器（§3.1）：列数自适应 2-6、间距 14、磁贴拉伸填满、空态提示文案。
final class HostGridView: NSView {
    var onTap: ((String) -> Void)?
    var onDoubleTap: ((String) -> Void)?

    private var tiles: [HostTileView] = []
    private let emptyLabel = NSTextField(labelWithString: "（暂无设备：点「立即刷新」扫描局域网）")

    private let gap: CGFloat = 14
    private let tileH: CGFloat = 120
    private let minTileW: CGFloat = 200

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        emptyLabel.font = Theme.caption()
        emptyLabel.textColor = Theme.text2
        emptyLabel.alignment = .center
        emptyLabel.isHidden = true
        addSubview(emptyLabel)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    /// 全量重建磁贴（3s 轮询/刷新调用；选中态由 selectedID 恢复）。
    /// viewportHeight = scroll clip 高度（空态时 doc 高度取它与 80 的较大者，保证垂直居中）。
    func reload(devices: [DeviceEntry], selectedID: String?, connectedID: String?,
                viewportHeight: CGFloat) {
        for t in tiles { t.removeFromSuperview() }
        tiles.removeAll()
        let w = max(bounds.width, 240)
        if devices.isEmpty {
            let h = max(viewportHeight, 80)
            frame = NSRect(x: 0, y: 0, width: w, height: h)
            emptyLabel.isHidden = false
            emptyLabel.frame = NSRect(x: 0, y: h / 2 - 10, width: w, height: 20)
            return
        }
        emptyLabel.isHidden = true
        var cols = Int((w + gap) / (minTileW + gap))
        cols = max(2, min(6, cols))
        let tileW = (w - gap * 2 - gap * CGFloat(cols - 1)) / CGFloat(cols)
        let rows = (devices.count + cols - 1) / cols
        let docH = gap * 2 + CGFloat(rows) * tileH + CGFloat(rows - 1) * gap
        frame = NSRect(x: 0, y: 0, width: w, height: docH)
        for (i, d) in devices.enumerated() {
            let row = i / cols
            let col = i % cols
            let tileState: HostTileView.State = (d.id == connectedID) ? .connected : .online
            let tile = HostTileView(host: d,
                                    isSelected: d.id == selectedID,
                                    state: tileState)
            tile.frame = NSRect(x: gap + CGFloat(col) * (tileW + gap),
                                y: docH - gap - CGFloat(row + 1) * tileH - CGFloat(row) * gap,
                                width: tileW, height: tileH)
            tile.relayout()
            tile.onTap = onTap
            tile.onDoubleTap = onDoubleTap
            addSubview(tile)
            tiles.append(tile)
        }
    }

    /// 仅更新选中态（单击选中，避免整表重建）。
    func setSelection(_ id: String?) {
        for t in tiles {
            t.isSelected = (t.hostID == id)
        }
    }

    /// v3 双板：主题切换后重着色磁贴与空态文案。
    func applyTheme() {
        for t in tiles { t.applyTheme() }
        emptyLabel.textColor = Theme.text2
    }
}