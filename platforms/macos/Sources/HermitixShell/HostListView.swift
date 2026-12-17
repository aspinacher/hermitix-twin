// 设备列表行视图 + 视图模式接线（规范 v2.1 §3.1「视图切换」：平铺 ⇄ 列表，默认=平铺；
// 用户要求 2026-12-17；入口=浏览页头右侧两态分段，与刷新控件同行）。
//
// 列表模式=行式（状态点+名称+地址小字+连接入口），信息密度优先：行高 44、hover/选中=
// elevated 底+选中 2px accent 描边（与磁贴同语义）、底部 Theme.border 发丝分隔线。
// 自定义 NSView+CALayer（循 HostTileView 风格，不用 NSCollectionView——盲写纪律：
// 失败模式更少）。单击选中/双击配对/页头「连接」钮语义与网格完全一致；连接入口=行右侧
// chevron 示能（A.7 决策记录）。
//
// 本文件同时承载 ShellController 视图模式接线扩展（循 FFIError.swift / Theme.swift
// 拆分先例——ShellController 800 行上限纪律，接线足迹最小化于此；消费的
// devices/selectedDeviceID/tileTapped/tileDoubleTapped/setStatus 已放开 private→internal）。
//
// 盲写注意：① SF Symbols systemSymbolName（macOS 11+）返回 optional——nil 退空图兜底，
// 首编清单第 20 条给 setLabel 文字备选；② NSSegmentedControl 图像段尺寸走 intrinsic——
// 宽度异常时调 buildUI 的 frame 宽。
import AppKit

/// 设备列表视图模式（v2.1 §3.1）。UserDefaults 键 `deviceListTile`（循 themeChoice/
/// showOverlayStats 先例；键缺失 = integer 0 = 平铺默认）。
enum DeviceViewMode: Int {
    case tile = 0   // 平铺（现状 HostGridView，默认）
    case list = 1   // 列表（行式 HostListView）

    static let defaultsKey = "deviceListTile"
}

/// 单行行视图：状态点+名称+地址小字+右侧 chevron（连接入口）。行高 44。
final class HostRowView: NSView {
    enum State { case online, connected, offline }

    let hostID: String
    var onTap: ((String) -> Void)?
    var onDoubleTap: ((String) -> Void)?

    private let nameLabel = NSTextField(labelWithString: "")
    private let addrLabel = NSTextField(labelWithString: "")
    private let dotView = NSView()
    private let chevronLabel = NSTextField(labelWithString: "›")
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
        super.init(frame: NSRect(x: 0, y: 0, width: 400, height: 44))
        wantsLayer = true

        nameLabel.font = Theme.cardTitle()
        nameLabel.textColor = Theme.text
        nameLabel.lineBreakMode = .byTruncatingTail
        addSubview(nameLabel)

        addrLabel.font = Theme.caption()
        addrLabel.textColor = Theme.text2
        addrLabel.lineBreakMode = .byTruncatingTail
        addSubview(addrLabel)

        dotView.wantsLayer = true
        dotView.layer?.cornerRadius = 4
        addSubview(dotView)

        chevronLabel.font = NSFont.systemFont(ofSize: 15, weight: .medium)
        chevronLabel.textColor = Theme.text2
        chevronLabel.alignment = .center
        addSubview(chevronLabel)

        self.isSelected = isSelected
        self.state = state
        relayout()
        // init 内属性 didSet 不触发（同 HostTileView）：状态点颜色必须显式上。
        updateDot()
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    /// 容器设置 frame 后显式调用重排子视图（盲写保守：不依赖 layout 回调时机）。
    func relayout() {
        let w = bounds.width
        let h = bounds.height
        dotView.frame = NSRect(x: 16, y: h / 2 - 4, width: 8, height: 8)
        nameLabel.frame = NSRect(x: 34, y: h / 2 + 1, width: max(w - 78, 0), height: 18)
        addrLabel.frame = NSRect(x: 34, y: h / 2 - 16, width: max(w - 78, 0), height: 14)
        chevronLabel.frame = NSRect(x: w - 30, y: h / 2 - 12, width: 20, height: 24)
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
        // 同 HostTileView：单击=选中；双击=选中+开配对卡。
        if event.clickCount >= 2 {
            onDoubleTap?(hostID)
        } else {
            onTap?(hostID)
        }
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        // 底部发丝分隔线（Theme.border；左右内缩 12——信息密度优先，无卡片底）。
        Theme.border.setFill()
        NSRect(x: 12, y: 0, width: max(bounds.width - 24, 0), height: 1).fill()
    }

    private func updateStyle() {
        let active = isSelected || hovering
        layer?.backgroundColor = active ? Theme.elevated.cgColor : NSColor.clear.cgColor
        layer?.borderWidth = isSelected ? 2 : 0
        layer?.borderColor = isSelected ? Theme.accent.cgColor : NSColor.clear.cgColor
        chevronLabel.textColor = isSelected ? Theme.accentText : Theme.text2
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

    /// v3 双板/v2.1：主题切换后重着色（HostListView.applyTheme 调用）。
    func applyTheme() {
        nameLabel.textColor = Theme.text
        addrLabel.textColor = Theme.text2
        updateStyle()
        updateDot()
    }
}

/// 行列表容器（§3.1 列表模式）：行高 44、顶对齐堆叠；空态文案同网格。
final class HostListView: NSView {
    var onRowTap: ((String) -> Void)?
    var onRowDoubleTap: ((String) -> Void)?

    private var rows: [HostRowView] = []
    private let emptyLabel = NSTextField(labelWithString: "（暂无设备：点「立即刷新」扫描局域网）")

    private let rowH: CGFloat = 44

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        emptyLabel.font = Theme.caption()
        emptyLabel.textColor = Theme.text2
        emptyLabel.alignment = .center
        emptyLabel.isHidden = true
        addSubview(emptyLabel)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    /// 全量重建行（3s 轮询/刷新/模式切换调用；选中态由 selectedID 恢复）。
    func reload(devices: [DeviceEntry], selectedID: String?, connectedID: String?,
                viewportHeight: CGFloat) {
        for r in rows { r.removeFromSuperview() }
        rows.removeAll()
        let w = max(bounds.width, 240)
        if devices.isEmpty {
            let h = max(viewportHeight, 80)
            frame = NSRect(x: 0, y: 0, width: w, height: h)
            emptyLabel.isHidden = false
            emptyLabel.frame = NSRect(x: 0, y: h / 2 - 10, width: w, height: 20)
            return
        }
        emptyLabel.isHidden = true
        let docH = max(CGFloat(devices.count) * rowH, viewportHeight)
        frame = NSRect(x: 0, y: 0, width: w, height: docH)
        for (i, d) in devices.enumerated() {
            let rowState: HostRowView.State = (d.id == connectedID) ? .connected : .online
            let row = HostRowView(host: d, isSelected: d.id == selectedID, state: rowState)
            row.frame = NSRect(x: 0, y: docH - CGFloat(i + 1) * rowH, width: w, height: rowH)
            row.relayout()
            row.onTap = onRowTap
            row.onDoubleTap = onRowDoubleTap
            addSubview(row)
            rows.append(row)
        }
    }

    /// 仅更新选中态（单击选中，避免整表重建）。
    func setSelection(_ id: String?) {
        for r in rows { r.isSelected = (r.hostID == id) }
    }

    /// v3 双板：主题切换后重着色行与空态文案。
    func applyTheme() {
        for r in rows { r.applyTheme() }
        emptyLabel.textColor = Theme.text2
    }
}

// MARK: - v2.1 视图模式接线扩展（自 ShellController.swift 拆出——800 行上限纪律；
// 语义：启动读持久值 + 切换即时重渲染；持久化循 themeChoice/showOverlayStats 先例）

extension ShellController {
    /// 当前视图模式：键缺失 = integer 0 = 平铺默认（循 ThemeChoice 先例）。
    var deviceViewMode: DeviceViewMode {
        DeviceViewMode(rawValue: UserDefaults.standard.integer(forKey: DeviceViewMode.defaultsKey)) ?? .tile
    }

    /// 两态分段（网格/列表图标；NSSegmentedControl 循主题行先例 4c59f18）：target/action
    /// 在此接线；selectedSegment 初值=持久值。SF Symbols nil → 空图兜底（首编清单第 20 条）。
    func makeViewSegment() -> NSSegmentedControl {
        let seg = NSSegmentedControl()
        seg.segmentCount = 2
        let gridImg = NSImage(systemSymbolName: "square.grid.2x2",
                              accessibilityDescription: "平铺")
        let listImg = NSImage(systemSymbolName: "list.bullet",
                              accessibilityDescription: "列表")
        seg.setImage(gridImg ?? NSImage(), forSegment: 0)
        seg.setImage(listImg ?? NSImage(), forSegment: 1)
        seg.trackingMode = .selectOne
        seg.selectedSegment = deviceViewMode.rawValue
        seg.target = self
        seg.action = #selector(viewModeChanged(_:))
        return seg
    }

    /// 分段切换：持久化 + 即时重渲染（文档视图切换 + 全量重建）。
    @objc func viewModeChanged(_ sender: NSSegmentedControl) {
        guard let mode = DeviceViewMode(rawValue: sender.selectedSegment),
              mode != deviceViewMode else { return }
        UserDefaults.standard.set(mode.rawValue, forKey: DeviceViewMode.defaultsKey)
        applyDeviceViewMode()
        setStatus("设备列表已切换为\(mode == .list ? "列表" : "平铺")视图")
    }

    /// 应用视图模式：分段回显 + 文档视图切换 + 按当前数据全量重建（buildUI 尾/切换调用）。
    func applyDeviceViewMode() {
        ensureDeviceListView()
        let mode = deviceViewMode
        viewSegment.selectedSegment = mode.rawValue
        deviceScroll.documentView = (mode == .list) ? deviceListView : gridView
        // 浏览页 session 恒 nil（showBrowse 仅在 teardownSession 置 nil 后）→ connectedID
        // 给 nil；极端时序由 3s 轮询 reloadDeviceList 补连接态。
        reloadDeviceList(devices, connectedID: nil)
    }

    /// 活动视图全量重建（3s 轮询/刷新/模式切换共用）。
    func reloadDeviceList(_ list: [DeviceEntry], connectedID: String?) {
        let viewportH = deviceScroll.contentView.bounds.height
        if deviceViewMode == .list {
            ensureDeviceListView()
            deviceListView.reload(devices: list, selectedID: selectedDeviceID,
                                  connectedID: connectedID, viewportHeight: viewportH)
        } else {
            gridView.reload(devices: list, selectedID: selectedDeviceID,
                            connectedID: connectedID, viewportHeight: viewportH)
        }
    }

    /// 单击选中：仅更新活动视图（两视图重建时都由 selectedID 恢复选中态）。
    func setDeviceSelection(_ id: String?) {
        if deviceViewMode == .list {
            ensureDeviceListView()
            deviceListView.setSelection(id)
        } else {
            gridView.setSelection(id)
        }
    }

    /// 行视图懒创建（首调=buildUI 尾 applyDeviceViewMode；宽度与网格一致）。
    private func ensureDeviceListView() {
        if deviceListView == nil {
            deviceListView = HostListView(frame: NSRect(x: 0, y: 0,
                                                        width: gridView.frame.width,
                                                        height: 40))
            deviceListView.autoresizingMask = [.width]
            deviceListView.onRowTap = { [weak self] id in self?.tileTapped(id) }
            deviceListView.onRowDoubleTap = { [weak self] id in self?.tileDoubleTapped(id) }
        }
    }
}
