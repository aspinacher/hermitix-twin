// Hermitix Twin — macOS 壳主控制器（P10 一期 Moonlight 风格化，盲写未验证）。
//
// 职责：页面编排（浏览磁贴网格 → ②e 应用网格 → 全屏流化）+ 配对卡/设置面板/StatusPill +
// 连接生命周期（connect → start_media(audio:false) → 应用网格 → start_app → 流化 →
// stop_media / on_session_lost）+ 错误话术分流。②e = 二期 AppTile（规范 v2 §3.0/§3.1）。
// UI 规范 = docs/design/UI-moonlight-style.md（§1 色板 / §3 布局语言 / §3.5 StatusPill）；
// 本轮协议/绑定零改动：bindings/、crates/ 只读，hermitix.swift 生成物不动，
// FFI 调用点与线程纪律与 P8 版完全一致。
// 行为参照鸿蒙 demo（platforms/harmony/examples/hermitix_client_demo.ets）：
// 版本自检 → 发现（listHosts 1500ms + 3s 轮询）→ PIN 6 位校验 → 连接 → 会话信息。
//
// 线程纪律：本类全部状态与 UI 只在主线程读写；阻塞型 FFI（listHosts/connect，
// 秒级）一律 DispatchQueue.global 后台执行，结果 marshal 回主线程。
import AppKit

/// 视频区容器：黑底 + 接受第一响应者（连接后 makeFirstResponder 到它，避免按键焦点
/// 停留在卡片输入框等控件上）+ NSTrackingArea 鼠标活动 → overlay 显隐触发（§3.2）。
final class VideoFocusView: NSView {
    override var acceptsFirstResponder: Bool { true }

    /// 任一鼠标活动（进入/移动）：控制器据此 reveal overlay 并重置 3s 隐藏计时。
    var onPresence: (() -> Void)?

    private var trackingArea: NSTrackingArea?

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
}

final class ShellController: NSObject, NSWindowDelegate {
    // ---- FFI 会话状态（仅主线程读写）----
    private var session: Session?
    private var mediaSink: ShellMediaSink?
    var devices: [DeviceEntry] = [] // v2.1：视图模式扩展读（HostListView.swift，循 Theme 先例）
    var selectedDeviceID: String? // v2.1：同上
    private var isRefreshing = false
    private var isBusy = false
    private var isShuttingDown = false
    private var pollTimer: Timer?
    private var statsTimer: Timer?
    /// 输入发送失败提示的限速时间戳（纳秒）：鼠标高频事件不刷屏。
    private var lastSendErrorAt: UInt64 = 0
    /// 音频热开关状态（设置面板；②e：网格期 audio=false，beginStreaming 开）。
    private var audioOn = false
    /// 窗口全屏状态（NSWindowDelegate 全屏回调同步）。
    private var isFullscreen = false

    // ---- 协作对象 ----
    private let audioOutput = AudioOutput()
    private var videoRenderer: VideoRenderer!
    private var inputBridge: InputBridge!

    // ---- UI ----
    // v3：7 属性（window/coreVersionLabel/gridView/placeholderLabel/overlay/
    // statusPill/gridPage）private→internal——Theme.swift applyTheme 扩展重着色需读；
    // headerTitle 新增（原 buildUI 局部变量）；v2.1：devices/selectedDeviceID/tileTapped/tileDoubleTapped/setStatus 放开（HostListView.swift 视图模式扩展读）。语义不变。
    var window: NSWindow?
    var headerTitle: NSTextField!
    var coreVersionLabel: NSTextField!
    private var refreshButton: NSButton!
    private var autoRefreshCheck: NSButton!
    private var connectButton: NSButton!
    private var browseContainer: NSView!
    var deviceScroll: NSScrollView! // CI 第三轮：HostListView.swift 视图模式扩展直读 → internal（循先例）
    var gridView: HostGridView!
    var deviceListView: HostListView!
    var viewSegment: NSSegmentedControl!
    private var videoFocusView: VideoFocusView!
    private var imageView: NSImageView!
    var placeholderLabel: NSTextField!
    var overlay: StreamingOverlay!
    var statusPill: StatusPill!
    private var pairingCard: PairingCard?
    private var settingsPanel: SettingsPanel?
    var gridPage: AppGridPage!
    private var coreVersionText = ""
    /// ②e 最近一次目录（listApps 成功结果；断开清空，重连重查）。
    private var catalogApps: [AppEntry] = []
    /// 目录查询进行中（重复触发守卫；结果按会话代丢弃）。
    private var isCatalogLoading = false
    /// start_app 进行中（磁贴重复点击守卫）。
    private var appLaunching = false
    /// v2 §3.2：「显示统计」开关 UserDefaults 键（缺省 false=统计行隐藏；壳内首个持久化项——
    /// 既有「3s 自动刷新」为内存态不持久，见 README-P10 A.4）。
    private static let showStatsKey = "showOverlayStats"

    // MARK: - 启动

    func start() {
        buildUI()
        // v3：主题切换重着色回调（物化 UI 此时已全部构建——applyTheme 安全）。
        Theme.onChange = { [weak self] in self?.applyTheme() }
        videoRenderer = VideoRenderer(imageView: imageView, placeholder: placeholderLabel)
        inputBridge = InputBridge(
            videoView: { [weak self] in self?.videoFocusView },
            onSendFailure: { [weak self] e in self?.reportSendError(e) })
        inputBridge.install()
        // 版本自检（循鸿蒙 demo aboutToAppear）：dylib 缺失/合同版本不匹配会在此暴露
        //（uniffi 生成代码以 fatalError 报契约/校验和失配——见 README 检查清单）。
        let ver = coreVersion()
        coreVersionText = ver
        coreVersionLabel.stringValue = "core \(ver)"
        setStatus("core \(ver)——选择主机磁贴，双击或点「连接」输入配对码（v1 盲写壳，未实测）")
        autoRefreshCheck.state = .on
        // v2 §3.2：恢复「显示统计」持久状态（缺省 false=隐藏；采样 timer 与开关解耦，见 startStatsTimer）。
        overlay.setStatsVisible(UserDefaults.standard.bool(forKey: ShellController.showStatsKey))
        startPolling()
        refreshDevices(manual: false)
    }

    // MARK: - UI 构建（浏览页：顶部工具条 + 磁贴网格；流化页：全屏视频 + overlay）

    private func buildUI() {
        let contentW: CGFloat = 1180
        let contentH: CGFloat = 760
        let headerH: CGFloat = 56

        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: contentW, height: contentH),
            // P10：加 .resizable——视频区随窗口自适应（§3.2 全屏优先的窗口级形态，
            // README D7）；系统级全屏 = 设置面板开关（toggleFullScreen）。
            styleMask: [.titled, .closable, .miniaturizable, .resizable],
            backing: .buffered,
            defer: false)
        window.title = "Hermitix Twin · macOS 壳（v1）"
        // 关窗后控制器仍被引用：禁止自动释放，否则 windowWillClose 后悬空。
        window.isReleasedWhenClosed = false
        window.delegate = self
        window.backgroundColor = Theme.bg
        window.minSize = NSSize(width: 900, height: 600)
        guard let content = window.contentView else { return }
        self.window = window

        // ---- 浏览页容器（工具条 + 磁贴网格滚动区）----
        browseContainer = NSView(frame: content.bounds)
        browseContainer.autoresizingMask = [.width, .height]
        content.addSubview(browseContainer)
        HomeBackground.installLayer(into: browseContainer) // v3.1 §3.6 首页背景层（最底子视图；实现=HomeBackground.swift——800 行纪律）

        let header = NSView(frame: NSRect(x: 0, y: contentH - headerH,
                                          width: contentW, height: headerH))
        header.autoresizingMask = [.width, .minYMargin]
        browseContainer.addSubview(header)

        headerTitle = NSTextField(labelWithString: "Hermitix Twin")
        headerTitle.font = NSFont.boldSystemFont(ofSize: 14)
        headerTitle.textColor = Theme.text
        headerTitle.frame = NSRect(x: 20, y: headerH / 2 - 9, width: 120, height: 18)
        header.addSubview(headerTitle)

        coreVersionLabel = NSTextField(labelWithString: "core …")
        coreVersionLabel.font = Theme.caption()
        coreVersionLabel.textColor = Theme.text2
        coreVersionLabel.frame = NSRect(x: 144, y: headerH / 2 - 8, width: 220, height: 16)
        header.addSubview(coreVersionLabel)

        // 右侧控件（右对齐排列；autoresizing minXMargin 保持贴右）。
        connectButton = NSButton(title: "连接", target: self, action: #selector(connectClicked(_:)))
        connectButton.bezelStyle = .rounded
        // 主操作 = 默认按钮（系统 accent 色调；强制 app accent 无稳定 API，README D4）。
        connectButton.keyEquivalent = "\r"
        connectButton.frame = NSRect(x: contentW - 20 - 88, y: headerH / 2 - 15,
                                     width: 88, height: 30)
        connectButton.autoresizingMask = [.minXMargin]
        header.addSubview(connectButton)

        autoRefreshCheck = NSButton(checkboxWithTitle: "3s 自动", target: self,
                                    action: #selector(autoRefreshToggled(_:)))
        autoRefreshCheck.frame = NSRect(x: contentW - 20 - 88 - 12 - 84, y: headerH / 2 - 11,
                                        width: 84, height: 22)
        autoRefreshCheck.autoresizingMask = [.minXMargin]
        header.addSubview(autoRefreshCheck)

        refreshButton = NSButton(title: "立即刷新", target: self, action: #selector(refreshClicked(_:)))
        refreshButton.bezelStyle = .rounded
        refreshButton.frame = NSRect(x: contentW - 20 - 88 - 12 - 84 - 12 - 100,
                                     y: headerH / 2 - 15, width: 100, height: 30)
        refreshButton.autoresizingMask = [.minXMargin]
        header.addSubview(refreshButton)

        // v2.1 §3.1：视图切换入口——两态分段（网格/列表图标；与刷新控件同行、置其左侧）。
        viewSegment = makeViewSegment()
        viewSegment.frame = NSRect(x: contentW - 20 - 88 - 12 - 84 - 12 - 100 - 12 - 80,
                                   y: headerH / 2 - 12, width: 80, height: 24)
        viewSegment.autoresizingMask = [.minXMargin]
        header.addSubview(viewSegment)

        deviceScroll = NSScrollView(frame: NSRect(x: 0, y: 0,
                                                  width: contentW, height: contentH - headerH))
        deviceScroll.autoresizingMask = [.width, .height]
        deviceScroll.hasVerticalScroller = true
        // Moonlight chrome 极少化：无边框、无背景（§0 原则）。
        deviceScroll.borderType = .noBorder
        deviceScroll.drawsBackground = false
        gridView = HostGridView(frame: NSRect(x: 0, y: 0, width: contentW, height: 40))
        gridView.autoresizingMask = [.width]
        gridView.onTap = { [weak self] id in self?.tileTapped(id) }
        gridView.onDoubleTap = { [weak self] id in self?.tileDoubleTapped(id) }
        deviceScroll.documentView = gridView
        browseContainer.addSubview(deviceScroll)

        // ---- ②e 应用网格页（browse → grid → streaming 三页；初始隐藏）----
        gridPage = AppGridPage(frame: content.bounds)
        gridPage.autoresizingMask = [.width, .height]
        gridPage.onTileTap = { [weak self] id in self?.appTileTapped(id) }
        gridPage.onDisconnect = { [weak self] in self?.disconnectClicked() }
        content.addSubview(gridPage)
        gridPage.isHidden = true

        // ---- 流化页容器（全屏优先 §3.2；初始隐藏）----
        videoFocusView = VideoFocusView(frame: content.bounds)
        videoFocusView.autoresizingMask = [.width, .height]
        videoFocusView.wantsLayer = true
        videoFocusView.layer?.backgroundColor = NSColor.black.cgColor
        videoFocusView.onPresence = { [weak self] in self?.overlay?.touch() }
        content.addSubview(videoFocusView)

        imageView = NSImageView(frame: videoFocusView.bounds)
        imageView.autoresizingMask = [.width, .height]
        imageView.imageScaling = .scaleProportionallyUpOrDown
        imageView.isEditable = false
        videoFocusView.addSubview(imageView)

        placeholderLabel = NSTextField(labelWithString: "等待视频流…")
        placeholderLabel.font = NSFont.systemFont(ofSize: 13)
        placeholderLabel.textColor = Theme.text2
        placeholderLabel.alignment = .center
        placeholderLabel.frame = NSRect(x: (contentW - 200) / 2, y: (contentH - 20) / 2,
                                        width: 200, height: 20)
        placeholderLabel.autoresizingMask = [.minXMargin, .maxXMargin, .minYMargin, .maxYMargin]
        videoFocusView.addSubview(placeholderLabel)

        overlay = StreamingOverlay(frame: videoFocusView.bounds)
        overlay.autoresizingMask = [.width, .height]
        overlay.onPresence = { [weak self] in self?.overlay?.touch() }
        overlay.onDisconnect = { [weak self] in self?.disconnectClicked() }
        overlay.onOpenSettings = { [weak self] in self?.openSettings() }
        videoFocusView.addSubview(overlay)

        videoFocusView.isHidden = true

        // ---- StatusPill（最后加 = 最上层；默认隐藏；§3.5）----
        statusPill = StatusPill(frame: NSRect(x: 0, y: 16, width: 10, height: 10))
        content.addSubview(statusPill)

        // v3 跟随系统：零尺寸外观代理（viewDidChangeEffectiveAppearance → 重解析，见 Theme.swift）。
        let proxy = ThemeAppearanceProxy(frame: .zero)
        proxy.onChange = { [weak self] in self?.themeAppearanceChanged() }
        content.addSubview(proxy)

        // v2.1 §3.1：初始视图模式=持久值（缺省=平铺）；空态重建在 applyDeviceViewMode 内。
        applyDeviceViewMode()
        window.center()
        window.makeKeyAndOrderFront(nil)
    }

    // MARK: - 页面切换（浏览 ↔ 流化）

    private func showBrowse() {
        videoFocusView.isHidden = true
        gridPage.isHidden = true
        browseContainer.isHidden = false
    }

    /// ②e：应用网格页（连接成功后、流化前的中间页）。
    private func showGridPage() {
        videoFocusView.isHidden = true
        browseContainer.isHidden = true
        gridPage.isHidden = false
    }

    private func showStreaming() {
        browseContainer.isHidden = true
        gridPage.isHidden = true
        videoFocusView.isHidden = false
    }

    // MARK: - 设备发现

    private func startPolling() {
        stopPolling()
        // 每 3s 触发一次 listHosts(1500)：每次会起/停一轮 mDNS 浏览（核心语义），
        // 3s 是鸿蒙 demo 建议节奏；刷新进行中时本轮跳过（refreshDevices 自守）。
        pollTimer = Timer.scheduledTimer(withTimeInterval: 3.0, repeats: true) { [weak self] _ in
            self?.refreshDevices(manual: false)
        }
    }

    private func stopPolling() {
        pollTimer?.invalidate()
        pollTimer = nil
    }

    @objc private func refreshClicked(_ sender: Any?) {
        refreshDevices(manual: true)
    }

    @objc private func autoRefreshToggled(_ sender: NSButton) {
        if sender.state == .on {
            startPolling()
        } else {
            stopPolling()
        }
    }

    /// 刷新设备列表：listHosts 阻塞 1500ms（mDNS 轮询窗，核心钳制 250ms-10s），
    /// 必须离开主线程执行；结果与错误均 marshal 回主线程。
    private func refreshDevices(manual: Bool) {
        guard !isRefreshing, !isShuttingDown else {
            if manual { setStatus("正在扫描，请稍候…") }
            return
        }
        isRefreshing = true
        if manual {
            refreshButton.isEnabled = false
            refreshButton.title = "扫描中…"
        }
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Result { try listHosts(timeoutMs: 1500) }
            DispatchQueue.main.async {
                guard let self = self, !self.isShuttingDown else { return }
                self.isRefreshing = false
                if manual {
                    self.refreshButton.isEnabled = true
                    self.refreshButton.title = "立即刷新"
                }
                switch result {
                case .success(let list):
                    self.devices = list
                    // 选中设备可能已消失：保留 id，列表里找不到再清空。
                    if let sel = self.selectedDeviceID,
                       !list.contains(where: { $0.id == sel }) {
                        self.selectedDeviceID = nil
                    }
                    // 会话态门（Android b6ae003 同法修，README D6）：流化中轮询只更新
                    // 磁贴数据，不覆盖状态提示（StatusPill 留给会话事件）。
                    let connectedID: String? = self.session.flatMap { sess in
                        self.devices.first(where: { $0.addr == sess.peerAddr() })?.id
                    }
                    self.reloadDeviceList(list, connectedID: connectedID)
                    if self.session == nil {
                        if list.isEmpty {
                            self.setStatus("未发现主机：确认对方已选择「我要投屏」")
                        } else {
                            self.setStatus("发现 \(list.count) 台主机：点击磁贴选中，双击或「连接」配对")
                        }
                    }
                case .failure(let error):
                    if self.session == nil {
                        self.setStatus(ErrorText.describe(error, context: "发现"), persistent: true)
                    }
                }
            }
        }
    }

    // MARK: - 磁贴交互（§3.1：单击选中 / 双击配对）

    func tileTapped(_ id: String) {
        guard session == nil else { return }
        selectedDeviceID = id
        setDeviceSelection(id)
        if let d = devices.first(where: { $0.id == id }) {
            setStatus("已选择 \(d.name)（\(d.addr)）：双击磁贴或点「连接」输入配对码")
        }
    }

    func tileDoubleTapped(_ id: String) {
        guard session == nil, !isBusy else { return }
        selectedDeviceID = id
        setDeviceSelection(id)
        guard let d = devices.first(where: { $0.id == id }) else { return }
        openPairingCard(device: d)
    }

    // MARK: - 配对卡（§3.3：居中卡片；错误=卡内 danger 小字）

    @objc private func connectClicked(_ sender: Any?) {
        guard !isBusy, session == nil else { return }
        guard let id = selectedDeviceID,
              let device = devices.first(where: { $0.id == id }) else {
            setStatus("请先选择一台主机磁贴")
            return
        }
        openPairingCard(device: device)
    }

    private func openPairingCard(device: DeviceEntry) {
        guard pairingCard == nil else { return }
        let card = PairingCard()
        pairingCard = card
        // MINOR#1 修复：两闭包原强捕获局部 card 又存于 card 本身 → 每次开关配对卡泄漏一个。
        // 现弱捕获（card 生命周期由控制器 pairingCard 持有；卡片存活期间闭包必然有效）。
        card.onConfirm = { [weak self, weak card] pin in
            card?.dismiss()
            self?.pairingCard = nil
            self?.updateConnectButton()
            self?.startConnect(device: device, pin: pin)
        }
        card.onCancel = { [weak self, weak card] in
            card?.dismiss()
            self?.pairingCard = nil
            self?.updateConnectButton()
        }
        guard let w = window else {
            pairingCard = nil
            return
        }
        card.present(over: w, hostName: device.name, hostAddr: device.addr)
        updateConnectButton()
    }

    private func updateConnectButton() {
        connectButton.isEnabled = session == nil && !isBusy && pairingCard == nil
    }

    // MARK: - 连接生命周期

    /// 开始连接（配对卡确认后；后台握手，语义与 P8 connectClicked 后台段一致）。
    private func startConnect(device: DeviceEntry, pin: String) {
        guard !isBusy, session == nil else { return }
        isBusy = true
        updateConnectButton()
        setStatus("正在连接 \(device.addr) …")
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            // connect = 同步握手（X25519 + PIN 校验往返；不可达约 3s 超时归 Network 域）。
            let idDir = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0].appendingPathComponent("HermitixTwin").path
            try? FileManager.default.createDirectory(atPath: idDir, withIntermediateDirectories: true)
            let result = Result { try connect(addr: device.addr, pin: pin, identityDir: idDir) }
            DispatchQueue.main.async {
                guard let self = self else { return }
                self.isBusy = false
                self.updateConnectButton()
                switch result {
                case .success(let s):
                    // 二审 MINOR#2：握手期间关窗——已建会话须 stopMedia 清理再丢弃。
                    if self.isShuttingDown {
                        try? s.stopMedia()
                    } else {
                        self.onConnected(s, deviceName: device.name)
                    }
                case .failure(let error):
                    self.setStatus(ErrorText.describe(error, context: "连接"), persistent: true)
                }
            }
        }
    }

    private func onConnected(_ s: Session, deviceName: String) {
        session = s
        // ②e 音频口径（lead 批准、Android 同形）：网格期 startMedia(audio:false)——
        // 浏览网格时静音；点磁贴进流化时在 beginStreaming 按 v1 默认开口径开门控。
        audioOn = false
        let sink = ShellMediaSink(
            renderer: videoRenderer,
            audio: audioOutput,
            statusHandler: { [weak self] text in self?.setStatus(text) },
            lostHandler: { [weak self] code, message in
                self?.handleSessionLost(code: code, message: message)
            })
        mediaSink = sink
        videoRenderer.reset()
        let hostText = deviceName.isEmpty ? s.peerAddr() : "\(deviceName) · \(s.peerAddr())"
        overlay.setHost(hostText)
        // 音频引擎先于 start_media 启动：环形缓冲就绪后 Rust 音频线程才有落点。
        if let msg = audioOutput.start() {
            setStatus("音频引擎启动失败（仅视频）：\(msg)", persistent: true)
        }
        do {
            try s.startMedia(sink: sink, audio: false)
        } catch {
            // 启动媒体失败：会话保留（可再 start），但 v1 简化为提示后由用户断开重连。
            // D8 保留：启动失败也切流化页（断开入口零删减）；错误驻留。
            showStreaming()
            overlay.touch()
            setStatus(ErrorText.describe(asFFIError(error), context: "启动媒体"), persistent: true)
            inputBridge.setEnabled(false)
            return
        }
        // ②e 流程变更：握手成功后不再自动起桌面流——进应用网格页；目录后台查询
        //（listApps 须管线在线，start_media 已先行；管线期主机采桌面=帧隐藏不显示）。
        gridPage.setHost(hostText)
        gridPage.reset()
        showGridPage()
        loadAppCatalog()
    }

    // MARK: - ②e 应用网格（目录查询 + 磁贴启动；规范 v2 §3.0/§3.1）

    /// 后台查询主机应用目录：listApps 阻塞 ≤5s（超时=Network 域 / 旧对端=Protocol 域
    /// 显式拒绝 <1s / 未启动=InvalidArgument——由 onConnected 的 start_media 顺序防住）。
    /// 成功 = 网格磁贴（桌面恒首位）；失败 = 降级：直接串流桌面 + 驻留 pill（契约第 4 条）。
    private func loadAppCatalog() {
        guard let s = session, !isCatalogLoading else { return }
        isCatalogLoading = true
        let generation = s.sessionIdHex()
        gridPage.setLoading("正在查询应用目录…")
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Result { try s.listApps() }
            DispatchQueue.main.async {
                guard let self = self else { return }
                self.isCatalogLoading = false
                // 会话代门：断开/重连竞态丢弃迟到结果（单槽后到覆盖同因——壳层兜底）。
                guard !self.isShuttingDown,
                      let cur = self.session, cur.sessionIdHex() == generation else { return }
                switch result {
                case .success(let apps):
                    self.catalogApps = apps
                    self.gridPage.setLoading(nil)
                    self.gridPage.reload(apps: apps)
                    self.setStatus("应用目录就绪（\(apps.count) 个应用 + 桌面入口）：点击磁贴开始串流")
                case .failure(let error):
                    NSLog("HermitixShell listApps 失败: \(error)")
                    self.gridPage.setLoading(nil)
                    // 降级不阻塞用户：管线已在连接时启动，直接进桌面流化 + 驻留话术。
                    self.beginStreaming(
                        finalStatus: "应用目录不可用，已直接串流桌面——点击本窗口即可回传键鼠（v1 本地事件）",
                        persistent: true)
                }
            }
        }
    }

    /// ②e 磁贴点击语义（契约第 3 条）：start_app 先、成功才进流化；失败 = 驻留话术
    ///（0x 码 + 主机 message 直出）+ 留在网格页不起流。start_app 阻塞 ≤5s → 后台执行。
    private func appTileTapped(_ appID: String) {
        guard let s = session, !isShuttingDown, !appLaunching else { return }
        let appName = appID == kAppGridDesktopID
            ? kAppGridDesktopName
            : (catalogApps.first(where: { $0.id == appID })?.name ?? appID)
        let generation = s.sessionIdHex()
        appLaunching = true
        setStatus("正在启动 \(appName)…")
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Result { try s.startApp(appId: appID) }
            DispatchQueue.main.async {
                guard let self = self else { return }
                self.appLaunching = false
                guard !self.isShuttingDown,
                      let cur = self.session, cur.sessionIdHex() == generation else { return }
                switch result {
                case .success:
                    let status = appID == kAppGridDesktopID
                        ? "已连接 \(s.peerAddr()) · 会话 \(s.sessionIdHex()) · epoch \(s.epoch())——点击本窗口即可回传键鼠（v1 本地事件）"
                        : "已启动 \(appName)（\(s.peerAddr())）——点击本窗口即可回传键鼠（v1 本地事件）"
                    self.beginStreaming(finalStatus: status)
                case .failure(let error):
                    let ffi = asFFIError(error)
                    // ②c 错误口径：主机可操作文案直出（应用未运行/无可见窗口/目录无此条目）；
                    // 不拼输入 v2 门等无关域话术（ErrorText.message 直出 message）。
                    self.setStatus("启动 \(appName) 失败（0x\(ErrorText.hex(ffi.codeForDisplay))）：\(ErrorText.message(ffi))",
                                   persistent: true)
                }
            }
        }
    }

    /// ②e 进流化共用尾段（磁贴启动成功 / 目录不可用降级共用）：音频门控在此开（v1 默认开
    /// 口径，失败 → 驻留提示、视频继续）；输入采集仅在此启用——网格期键鼠不回传主机。
    private func beginStreaming(finalStatus: String, persistent: Bool = false) {
        guard let s = session else { return }
        var audioError: String?
        if !audioOn {
            do {
                try s.setAudioEnabled(on: true)
                audioOn = true
            } catch {
                audioError = ErrorText.message(asFFIError(error))
            }
        }
        showStreaming()
        overlay.touch()
        startStatsTimer()
        inputBridge.updateSession(s)
        inputBridge.setEnabled(true)
        window?.makeFirstResponder(videoFocusView)
        setStatus(finalStatus, persistent: persistent)
        if let audioError = audioError {
            // 音频错误后于 finalStatus 置驻留（D10：驻留到下次用户操作）。
            setStatus("音频开启失败（仅视频，设置面板可重试）：\(audioError)", persistent: true)
        }
    }

    /// overlay 断开按钮（§3.2：即确认、不再二次弹窗）。
    private func disconnectClicked() {
        guard session != nil else {
            setStatus("当前没有会话")
            return
        }
        teardownSession(finalStatus: "已断开（stop_media 完成，可重新连接）")
    }

    /// 会话终断（Rust 分发线程 → 主线程）。v1 不自动重连（壳驱动语义，设计 §2.1/O2）。
    private func handleSessionLost(code: UInt16, message: String) {
        teardownSession(finalStatus:
            "会话已断开（0x\(ErrorText.hex(code))）：\(message)——请重新选择主机连接")
    }

    /// 停止媒体并复位全部会话态（断开/会话终断共用；关窗另走 windowWillClose）。
    private func teardownSession(finalStatus: String?) {
        if let s = session {
            do {
                // stop_media 幂等：停分发/音频/keepalive 三线程并 join（通常毫秒级）。
                try s.stopMedia()
            } catch {
                NSLog("HermitixShell stopMedia 失败: \(error)")
            }
        }
        session = nil
        mediaSink = nil
        audioOn = false
        inputBridge.setEnabled(false)
        inputBridge.updateSession(nil)
        audioOutput.stop()
        stopStatsTimer()
        closeSettingsPanel()
        overlay.conceal()
        showBrowse()
        // ②e：清目录与网格页（重连重查；在途查询/启动结果由会话代门丢弃）。
        catalogApps = []
        isCatalogLoading = false
        appLaunching = false
        gridPage.reset()
        if let finalStatus = finalStatus {
            setStatus(finalStatus, persistent: true)
        }
    }

    // MARK: - 会话统计（壳侧自测，README D2：Session 协议无统计方法）

    /// 统计采样 timer 与「显示统计」开关解耦：开关只控 label 显隐（隐藏=零渲染开销），
    /// 切换开关无需重启 timer（v2 §3.2）。
    private func startStatsTimer() {
        stopStatsTimer()
        statsTimer = Timer.scheduledTimer(withTimeInterval: 1.0, repeats: true) { [weak self] _ in
            self?.updateOverlayStats()
        }
        updateOverlayStats()
    }

    private func stopStatsTimer() {
        statsTimer?.invalidate()
        statsTimer = nil
    }

    private func updateOverlayStats() {
        guard let s = session else { return }
        let (fps, bps) = videoRenderer.sampleStats()
        let text = String(format: "%.0f fps · %@ · epoch %llu",
                         fps, ShellController.formatRate(bps), s.epoch())
        overlay.updateStats(text)
    }

    private static func formatRate(_ bytesPerSec: Double) -> String {
        if bytesPerSec >= 1_000_000 {
            return String(format: "%.1f MB/s", bytesPerSec / 1_000_000)
        }
        if bytesPerSec >= 1_000 {
            return String(format: "%.0f KB/s", bytesPerSec / 1_000)
        }
        return String(format: "%.0f B/s", bytesPerSec)
    }

    // MARK: - 设置面板（§3.4：overlay gear → 模态面板）

    private func openSettings() {
        guard let s = session, let w = window else { return }
        closeSettingsPanel()
        let panel = SettingsPanel()
        panel.onAudioToggled = { [weak self, weak panel] on in
            guard let self = self, let sess = self.session else { return }
            do {
                // setAudioEnabled = FFI 既有方法（生成物 :736），一期接 UI、协议零改动。
                try sess.setAudioEnabled(on: on)
                self.audioOn = on
                self.setStatus("音频已\(on ? "开启" : "关闭")")
            } catch {
                self.setStatus(ErrorText.describe(asFFIError(error), context: "音频开关"),
                               persistent: true)
                panel?.setAudioSwitch(self.audioOn) // 失败回弹开关。
            }
        }
        panel.onFullscreenToggled = { [weak self] _ in
            self?.window?.toggleFullScreen(nil)
        }
        panel.onAutoRefreshToggled = { [weak self] on in
            guard let self = self else { return }
            // 与浏览页头部勾选双向同步（两处入口同一状态）。
            self.autoRefreshCheck.state = on ? .on : .off
            if on {
                self.startPolling()
            } else {
                self.stopPolling()
            }
        }
        panel.onStatsToggled = { [weak self] on in
            guard let self = self else { return }
            // v2 §3.2：UserDefaults 持久化 + overlay 统计行即时显隐。
            UserDefaults.standard.set(on, forKey: ShellController.showStatsKey)
            self.overlay.setStatsVisible(on)
        }
        panel.onThemeChanged = { [weak self] choice in
            guard let self = self else { return }
            // v3：持久化 + palette + appearance 三态一次完成（onChange → applyTheme 重着色主 UI）。
            Theme.apply(choice)
            self.setStatus("主题已切换：\(choice.label)")
            // 面板下一帧整体重建（全部视图重读当前色板）——避免在控件回调内自关窗。
            DispatchQueue.main.async { [weak self] in self?.openSettings() }
        }
        panel.onClose = { [weak self] in self?.closeSettingsPanel() }
        settingsPanel = panel
        panel.present(over: w,
                      info: [("主机", s.peerAddr()),
                             ("会话 ID", s.sessionIdHex()),
                             ("epoch", String(s.epoch())),
                             ("核心版本", coreVersionText)],
                      audioOn: audioOn,
                      fullscreen: isFullscreen,
                      autoRefresh: autoRefreshCheck.state == .on,
                      statsVisible: overlay.statsVisible)
    }

    private func closeSettingsPanel() {
        settingsPanel?.dismiss()
        settingsPanel = nil
    }

    // MARK: - 错误提示

    /// 输入发送失败：2s 限速 + Protocol 变体一次性 v2 门提示（组合键/触摸需协议 v2）。
    private func reportSendError(_ error: HermitixFfiError) {
        let now = DispatchTime.now().uptimeNanoseconds
        if lastSendErrorAt != 0, now &- lastSendErrorAt < 2_000_000_000 {
            return
        }
        lastSendErrorAt = now
        var text = "输入发送失败（0x\(ErrorText.hex(error.codeForDisplay))）"
        switch error {
        case .Protocol(_, _):
            text += "——组合键/触摸需协议 v2，对端可能版本过低；可先只用无修饰按键与鼠标"
        default:
            break
        }
        setStatus(text, persistent: true)
    }

    /// 主线程专用：更新 StatusPill（§3.5）。persistent = 错误/关键会话事件驻留。
    func setStatus(_ text: String, persistent: Bool = false) {
        guard !isShuttingDown else { return }
        statusPill.show(text, persistent: persistent)
    }

    // MARK: - NSWindowDelegate

    func windowWillClose(_ notification: Notification) {
        isShuttingDown = true
        stopPolling()
        stopStatsTimer()
        // 子卡片先关（child window 不随主窗自动关闭）。
        pairingCard?.dismiss()
        pairingCard = nil
        closeSettingsPanel()
        inputBridge.remove()
        if let s = session {
            // stop_media join 三线程：主线程同步执行（通常毫秒级；极端看门狗 12s——README）。
            do {
                try s.stopMedia()
            } catch {
                NSLog("HermitixShell 关窗 stopMedia 失败: \(error)")
            }
            session = nil
        }
        mediaSink = nil
        audioOutput.stop()
        videoRenderer.shutdown()
    }

    /// 全屏状态同步（设置面板开关回显）。
    func windowDidEnterFullScreen(_ notification: Notification) {
        isFullscreen = true
        settingsPanel?.setFullscreenSwitch(true)
    }

    func windowDidExitFullScreen(_ notification: Notification) {
        isFullscreen = false
        settingsPanel?.setFullscreenSwitch(false)
    }
}

// v3：asFFIError / HermitixFfiError.codeForDisplay 拆至 FFIError.swift（800 行上限纪律，语义零改动）。
