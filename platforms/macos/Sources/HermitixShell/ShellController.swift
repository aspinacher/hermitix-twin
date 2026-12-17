// Hermitix Twin — macOS 壳主控制器（P8，盲写未验证）。
//
// 职责：单窗 UI（设备列表/PIN/连接/断开/状态行/视频区）+ 连接生命周期
//（connect → start_media → 运行中回调 → stop_media / on_session_lost）+ 错误话术分流。
// 行为参照鸿蒙 demo（platforms/harmony/examples/hermitix_client_demo.ets）：
// 版本自检 → 发现（listHosts 1500ms + 3s 轮询）→ PIN 6 位校验 → 连接 → 会话信息。
//
// 线程纪律：本类全部状态与 UI 只在主线程读写；阻塞型 FFI（listHosts/connect，
// 秒级）一律 DispatchQueue.global 后台执行，结果 marshal 回主线程。
import AppKit

/// 视频区容器：黑底 + 接受第一响应者（连接后 makeFirstResponder 到它，
/// 避免按键焦点停留在 PIN 输入框等控件上）。
final class VideoFocusView: NSView {
    override var acceptsFirstResponder: Bool { true }
}

final class ShellController: NSObject, NSWindowDelegate {
    // ---- FFI 会话状态（仅主线程读写）----
    private var session: Session?
    private var mediaSink: ShellMediaSink?
    private var devices: [DeviceEntry] = []
    private var selectedDeviceID: String?
    private var isRefreshing = false
    private var isBusy = false
    private var isShuttingDown = false
    private var pollTimer: Timer?
    /// 输入发送失败提示的限速时间戳（纳秒）：鼠标高频事件不刷屏。
    private var lastSendErrorAt: UInt64 = 0

    // ---- 协作对象 ----
    private let audioOutput = AudioOutput()
    private var videoRenderer: VideoRenderer!
    private var inputBridge: InputBridge!

    // ---- UI ----
    private var window: NSWindow?
    private var titleLabel: NSTextField!
    private var refreshButton: NSButton!
    private var autoRefreshCheck: NSButton!
    private var deviceScroll: NSScrollView!
    private var deviceDoc: NSView!
    private var pinField: NSTextField!
    private var connectButton: NSButton!
    private var disconnectButton: NSButton!
    private var statusLabel: NSTextField!
    private var videoFocusView: VideoFocusView!
    private var imageView: NSImageView!

    // MARK: - 启动

    func start() {
        buildUI()
        videoRenderer = VideoRenderer(imageView: imageView, placeholder: placeholderLabel)
        inputBridge = InputBridge(
            videoView: { [weak self] in self?.videoFocusView },
            onSendFailure: { [weak self] e in self?.reportSendError(e) })
        inputBridge.install()
        // 版本自检（循鸿蒙 demo aboutToAppear）：dylib 缺失/合同版本不匹配会在此暴露
        //（uniffi 生成代码以 fatalError 报契约/校验和失配——见 README 检查清单）。
        let ver = coreVersion()
        titleLabel.stringValue = "Hermitix Twin · core \(ver)"
        setStatus("core \(ver)——选择主机、输入 6 位配对码后点「连接」（v1 盲写壳，未实测）")
        autoRefreshCheck.state = .on
        startPolling()
        refreshDevices(manual: false)
    }

    // MARK: - UI 构建（固定尺寸窗口，手工 frame；窗口不可缩放，v1 从简）

    private func buildUI() {
        let contentW: CGFloat = 1120
        let contentH: CGFloat = 700
        let panelW: CGFloat = 280
        let panelH: CGFloat = contentH - 60 - 8

        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: contentW, height: contentH),
            styleMask: [.titled, .closable, .miniaturizable],
            backing: .buffered,
            defer: false)
        window.title = "Hermitix Twin · macOS 壳（v1）"
        // 关窗后控制器仍被引用：禁止自动释放，否则 windowWillClose 后悬空。
        window.isReleasedWhenClosed = false
        window.delegate = self
        guard let content = window.contentView else { return }
        self.window = window

        // 左侧控制面板（手工 frame，y 自底向上；pRect 做顶部对齐换算）。
        let panel = NSView(frame: NSRect(x: 12, y: 60, width: panelW, height: panelH))
        content.addSubview(panel)
        func pRect(_ top: CGFloat, _ h: CGFloat, _ w: CGFloat, x: CGFloat = 0) -> NSRect {
            return NSRect(x: x, y: panelH - top - h, width: w, height: h)
        }

        titleLabel = NSTextField(labelWithString: "Hermitix Twin")
        titleLabel.frame = pRect(0, 20, panelW)
        titleLabel.font = NSFont.boldSystemFont(ofSize: 13)
        panel.addSubview(titleLabel)

        refreshButton = NSButton(title: "立即刷新", target: self, action: #selector(refreshClicked(_:)))
        refreshButton.frame = pRect(26, 28, 120)
        panel.addSubview(refreshButton)

        autoRefreshCheck = NSButton(checkboxWithTitle: "3s 自动", target: self, action: #selector(autoRefreshToggled(_:)))
        autoRefreshCheck.frame = pRect(28, 24, 140, x: 128)
        panel.addSubview(autoRefreshCheck)

        deviceScroll = NSScrollView(frame: pRect(62, 320, panelW))
        deviceScroll.hasVerticalScroller = true
        deviceScroll.borderType = .bezelBorder
        deviceDoc = NSView(frame: NSRect(x: 0, y: 0, width: panelW - 4, height: 40))
        deviceScroll.documentView = deviceDoc
        panel.addSubview(deviceScroll)

        let pinLabel = NSTextField(labelWithString: "配对码（主机界面展示）")
        pinLabel.frame = pRect(392, 16, panelW)
        pinLabel.font = NSFont.systemFont(ofSize: 11)
        pinLabel.textColor = .secondaryLabelColor
        panel.addSubview(pinLabel)

        pinField = NSTextField(frame: pRect(410, 24, panelW))
        pinField.placeholderString = "6 位数字"
        pinField.font = NSFont.systemFont(ofSize: 12)
        panel.addSubview(pinField)

        connectButton = NSButton(title: "连接", target: self, action: #selector(connectClicked(_:)))
        connectButton.frame = pRect(444, 30, 120)
        panel.addSubview(connectButton)

        disconnectButton = NSButton(title: "断开", target: self, action: #selector(disconnectClicked(_:)))
        disconnectButton.frame = pRect(444, 30, 130, x: 130)
        disconnectButton.isEnabled = false
        panel.addSubview(disconnectButton)

        let hint = NSTextField(wrappingLabelWithString:
            "v1 说明：仅本窗口聚焦时回传键鼠（本地事件监控，非全局采集）；「断开」或关窗会停止媒体。首编/运行问题见 platforms/macos/README.md。")
        hint.frame = pRect(486, 120, panelW)
        hint.font = NSFont.systemFont(ofSize: 11)
        hint.textColor = .secondaryLabelColor
        panel.addSubview(hint)

        // 右侧视频区（黑底容器 + 等比缩放图像视图 + 占位提示）。
        let videoX = 12 + panelW + 12
        let videoW = contentW - videoX - 12
        videoFocusView = VideoFocusView(frame: NSRect(x: videoX, y: 60, width: videoW, height: panelH))
        videoFocusView.wantsLayer = true
        videoFocusView.layer?.backgroundColor = NSColor.black.cgColor
        content.addSubview(videoFocusView)

        imageView = NSImageView(frame: videoFocusView.bounds.insetBy(dx: 8, dy: 8))
        imageView.autoresizingMask = [.width, .height]
        imageView.imageScaling = .scaleProportionallyUpOrDown
        imageView.isEditable = false
        videoFocusView.addSubview(imageView)

        let placeholder = NSTextField(labelWithString: "等待视频流…")
        placeholder.frame = NSRect(x: (videoW - 120) / 2, y: (panelH - 20) / 2, width: 120, height: 20)
        placeholder.autoresizingMask = [.minXMargin, .maxXMargin, .minYMargin, .maxYMargin]
        placeholder.alignment = .center
        placeholder.textColor = NSColor(white: 0.65, alpha: 1.0)
        placeholder.font = NSFont.systemFont(ofSize: 13)
        videoFocusView.addSubview(placeholder)
        placeholderLabel = placeholder

        // 底部状态行（换行标签，非模态提示都落这里）。
        statusLabel = NSTextField(wrappingLabelWithString: "…")
        statusLabel.frame = NSRect(x: 12, y: 8, width: contentW - 24, height: 44)
        statusLabel.font = NSFont.systemFont(ofSize: 12)
        statusLabel.textColor = .secondaryLabelColor
        content.addSubview(statusLabel)

        window.center()
        window.makeKeyAndOrderFront(nil)
    }

    private var placeholderLabel: NSTextField!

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
                    self.reloadDeviceList()
                    if list.isEmpty {
                        self.setStatus("未发现主机：确认对方已选择「我要投屏」")
                    } else {
                        self.setStatus("发现 \(list.count) 台主机：点击列表行选中，输入配对码后「连接」")
                    }
                case .failure(let error):
                    self.setStatus(ErrorText.describe(error, context: "发现"))
                }
            }
        }
    }

    private func reloadDeviceList() {
        for v in deviceDoc.subviews {
            v.removeFromSuperview()
        }
        let rowH: CGFloat = 30
        let gap: CGFloat = 4
        let margin: CGFloat = 8
        let n = devices.count
        let h: CGFloat = n == 0 ? 40 : margin * 2 + CGFloat(n) * rowH + CGFloat(n - 1) * gap
        let w = max(120, deviceScroll.contentView.bounds.width)
        deviceDoc.frame = NSRect(x: 0, y: 0, width: w, height: h)
        if n == 0 {
            let empty = NSTextField(labelWithString: "（暂无设备：点「立即刷新」扫描局域网）")
            empty.frame = NSRect(x: margin, y: 10, width: w - margin * 2, height: 20)
            empty.font = NSFont.systemFont(ofSize: 11)
            empty.textColor = .secondaryLabelColor
            deviceDoc.addSubview(empty)
            return
        }
        for (i, d) in devices.enumerated() {
            let mark = d.id == selectedDeviceID ? "● " : "○ "
            let b = NSButton(title: mark + "\(d.name) · \(d.addr)",
                             target: self, action: #selector(deviceRowClicked(_:)))
            // 行高紧凑：去掉标准按 inset，用 regularSquare 边框更接近列表行。
            b.bezelStyle = .regularSquare
            b.frame = NSRect(x: margin,
                             y: h - margin - CGFloat(i + 1) * rowH - CGFloat(i) * gap,
                             width: w - margin * 2,
                             height: rowH)
            b.identifier = NSUserInterfaceItemIdentifier(d.id)
            deviceDoc.addSubview(b)
        }
    }

    @objc private func deviceRowClicked(_ sender: NSButton) {
        guard let id = sender.identifier?.rawValue else { return }
        selectedDeviceID = id
        reloadDeviceList()
        if let d = devices.first(where: { $0.id == id }) {
            setStatus("已选择 \(d.name)（\(d.addr)）：输入 6 位配对码后点「连接」")
        }
    }

    // MARK: - 连接生命周期

    @objc private func connectClicked(_ sender: Any?) {
        guard !isBusy, session == nil else { return }
        guard let device = devices.first(where: { $0.id == selectedDeviceID }) else {
            setStatus("请先在左侧列表点击选择一台主机")
            return
        }
        let pin = pinField.stringValue
        // 二审 MINOR#3：只收 ASCII 数字（½/全角５会被主机 InvalidArgument 拒）。
        guard pin.count == 6, pin.allSatisfy({ $0.isNumber && $0.isASCII }) else {
            // 循鸿蒙 demo：6 位数字校验（无 PIN 模式需改此处，见 README）。
            setStatus("请输入主机界面展示的 6 位数字配对码")
            return
        }
        isBusy = true
        connectButton.isEnabled = false
        setStatus("正在连接 \(device.addr) …")
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            // connect = 同步握手（X25519 + PIN 校验往返；不可达约 3s 超时归 Network 域）。
            let result = Result { try connect(addr: device.addr, pin: pin) }
            DispatchQueue.main.async {
                guard let self = self else { return }
                self.isBusy = false
                self.connectButton.isEnabled = true
                switch result {
                case .success(let s):
                    // 二审 MINOR#2：握手期间关窗——已建会话须 stopMedia 清理再丢弃。
                    if self.isShuttingDown {
                        try? s.stopMedia()
                    } else {
                        self.onConnected(s)
                    }
                case .failure(let error):
                    self.setStatus(ErrorText.describe(error, context: "连接"))
                }
            }
        }
    }

    private func onConnected(_ s: Session) {
        session = s
        disconnectButton.isEnabled = true
        let sink = ShellMediaSink(
            renderer: videoRenderer,
            audio: audioOutput,
            statusHandler: { [weak self] text in self?.setStatus(text) },
            lostHandler: { [weak self] code, message in
                self?.handleSessionLost(code: code, message: message)
            })
        mediaSink = sink
        videoRenderer.reset()
        // 音频引擎先于 start_media 启动：环形缓冲就绪后 Rust 音频线程才有落点。
        if let msg = audioOutput.start() {
            setStatus("音频引擎启动失败（仅视频）：\(msg)")
        }
        do {
            try s.startMedia(sink: sink, audio: true)
        } catch {
            // 启动媒体失败：会话保留（可再 start），但 v1 简化为提示后由用户断开重连。
            setStatus(ErrorText.describe(asFFIError(error), context: "启动媒体"))
            inputBridge.setEnabled(false)
            return
        }
        inputBridge.updateSession(s)
        inputBridge.setEnabled(true)
        pinField.isEnabled = false // 焦点离开输入框：连接后按键全部回传主机。
        window?.makeFirstResponder(videoFocusView)
        setStatus("已连接 \(s.peerAddr()) · 会话 \(s.sessionIdHex()) · epoch \(s.epoch())——点击本窗口即可回传键鼠（v1 本地事件）")
    }

    @objc private func disconnectClicked(_ sender: Any?) {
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

    /// 停止媒体并复位全部会话态（断开按钮/会话终断共用；关窗另走 windowWillClose）。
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
        inputBridge.setEnabled(false)
        inputBridge.updateSession(nil)
        audioOutput.stop()
        disconnectButton.isEnabled = false
        pinField.isEnabled = true
        if let finalStatus = finalStatus {
            setStatus(finalStatus)
        }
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
        setStatus(text)
    }

    /// 主线程专用：更新状态行。
    private func setStatus(_ text: String) {
        guard !isShuttingDown else { return }
        statusLabel.stringValue = text
    }

    // MARK: - NSWindowDelegate

    func windowWillClose(_ notification: Notification) {
        isShuttingDown = true
        stopPolling()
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
}

/// 辅助：把任意 Error 收敛为 HermitixFfiError（非 FFI 错误给泛化 InvalidArgument 展示）。
private func asFFIError(_ error: Error) -> HermitixFfiError {
    if let e = error as? HermitixFfiError {
        return e
    }
    return .InvalidArgument(code: 0, message: error.localizedDescription)
}

private extension HermitixFfiError {
    /// 展示用码（reportSendError 拼话术用）。
    var codeForDisplay: UInt16 {
        switch self {
        case .InvalidArgument(let code, _): return code
        case .Protocol(let code, _): return code
        case .Capture(let code, _): return code
        case .Encode(let code, _): return code
        case .Decode(let code, _): return code
        case .Media(let code, _): return code
        case .Config(let code, _): return code
        case .Discovery(let code, _): return code
        case .Input(let code, _): return code
        case .Network(let code, _): return code
        case .PinMismatch(let code, _): return code
        case .PinLocked(let code, _): return code
        case .TrustRevoked(let code, _): return code
        }
    }
}
