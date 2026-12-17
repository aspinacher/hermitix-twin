// 设置模态面板（P10 一期 §3.4）：壳无常驻导航——入口=流化 overlay gear（控制器接线）。
// 分组卡片（surface、一行一项）：会话信息（只读）/ 观看（音频 + 全屏 + 显示统计开关）/
// 通用（3s 自动刷新与浏览页头部勾选双向同步 + v3 主题行 浅色/深色/跟随系统，§3.4 +
// v3.1 §3.6 背景图片行——状态/选择/清除；实现 = HomeBackground.swift HomeBackgroundRowView）。
// 底色 = Theme.bg（分组卡才是 surface）。
// v2 §3.2：「显示统计」= 流化 overlay 统计行开关（默认关；控制器 UserDefaults 持久化）。
// v3 §1.2：主题行 = ThemeChoice 三态分段（NSSegmentedControl 系统原生即 §3.4 胶囊形态）。
//
// 盲写注意：① NSSwitch 开态颜色跟随系统 accent（macOS 14 前无强制 app accent 的
// 稳定公开 API）——与 §1 accent 的视觉偏差已记录（README D4）；② NSSwitch 定位用
// intrinsicContentSize（若为零退 44×24 显式尺寸）；③ toggleFullScreen 需 titled+
// resizable（主窗已加 .resizable）。见 README 首编检查清单第 16/17 条。
import AppKit

final class SettingsPanel: NSObject {
    private let window: ChildCardWindow
    private let content: NSView

    private let cardW: CGFloat = 340
    private let panelW: CGFloat = 380
    private let rowH: CGFloat = 32

    /// 信息卡值标签（与 present 的 info 行同序更新）。
    private var infoValues: [NSTextField] = []
    private let audioSwitch = NSSwitch()
    private let fullscreenSwitch = NSSwitch()
    private let statsSwitch = NSSwitch()
    private let themeSegment = NSSegmentedControl()
    private var autoCheck: NSButton?

    var onAudioToggled: ((Bool) -> Void)?
    var onFullscreenToggled: ((Bool) -> Void)?
    var onStatsToggled: ((Bool) -> Void)?
    var onThemeChanged: ((ThemeChoice) -> Void)?
    var onAutoRefreshToggled: ((Bool) -> Void)?
    var onClose: (() -> Void)?

    override init() {
        // v3.1：通用组 +背景图片行（+34）→ 544+34=578（复算：通用卡底 67 > 关闭钮顶 46，
        // 余 21——A.6 同式；HomeBackgroundRowView intrinsic 260×26，reserved 同值）。
        let panelH: CGFloat = 578
        (window, content) = CardBuilder.make(width: 380, height: panelH, radius: 16,
                                             bg: Theme.bg)
        super.init()

        let title = NSTextField(labelWithString: "设置")
        title.font = Theme.panelTitle()
        title.textColor = Theme.text
        title.frame = NSRect(x: 20, y: panelH - 44, width: 340, height: 22)
        content.addSubview(title)

        audioSwitch.target = self
        audioSwitch.action = #selector(audioToggled(_:))
        fullscreenSwitch.target = self
        fullscreenSwitch.action = #selector(fullscreenToggled(_:))
        statsSwitch.target = self
        statsSwitch.action = #selector(statsToggled(_:))
        // v3 主题行：三态分段（label 顺序 = ThemeChoice.rawValue 顺序；面板每次开启重建，
        // selectedSegment 初值 = 当前持久选择）。
        themeSegment.segmentCount = 3
        themeSegment.setLabel("浅色", forSegment: 0)
        themeSegment.setLabel("深色", forSegment: 1)
        themeSegment.setLabel("跟随系统", forSegment: 2)
        themeSegment.trackingMode = .selectOne
        themeSegment.selectedSegment = Theme.choice.rawValue
        themeSegment.target = self
        themeSegment.action = #selector(themeChanged(_:))

        var y = panelH - 44 - 16
        y = sectionCaption("会话信息", y: y)
        y = infoCard(top: y)
        y = sectionCaption("观看", y: y)
        y = toggleCard(top: y, rows: [
            ("音频", audioSwitch, 34),
            ("全屏窗口", fullscreenSwitch, 34),
            ("显示统计", statsSwitch, 34),
        ])
        y = sectionCaption("通用", y: y)
        let auto = NSButton(checkboxWithTitle: "3s 自动刷新", target: self,
                            action: #selector(autoToggled(_:)))
        autoCheck = auto
        _ = toggleCard(top: y, rows: [
            ("", auto, 30),
            ("主题", themeSegment, 34),
            // v3.1 §3.6：背景图片行（选择/清除直接调 store + 物化——控制器零接线；状态行
            // 自足反馈，android 同口径）。
            ("背景图片", HomeBackgroundRowView(frame: .zero), 34),
        ])

        let close = NSButton(title: "关闭", target: self, action: #selector(closeTapped))
        close.bezelStyle = .rounded
        close.keyEquivalent = "\r"
        close.frame = NSRect(x: panelW - 20 - 88, y: 16, width: 88, height: 30)
        content.addSubview(close)

        window.onCancel = { [weak self] in self?.closeTapped(nil) }
    }

    /// 展示面板：info 行（主机/会话/epoch/核心版本）+ 各开关初值。
    func present(over parent: NSWindow, info: [(String, String)],
                 audioOn: Bool, fullscreen: Bool, autoRefresh: Bool,
                 statsVisible: Bool) {
        for (i, row) in info.enumerated() where i < infoValues.count {
            infoValues[i].stringValue = row.1
        }
        audioSwitch.state = audioOn ? .on : .off
        fullscreenSwitch.state = fullscreen ? .on : .off
        autoCheck?.state = autoRefresh ? .on : .off
        statsSwitch.state = statsVisible ? .on : .off
        CardBuilder.attach(window, to: parent)
    }

    func dismiss() {
        if let p = window.parent {
            p.removeChildWindow(window)
        }
        window.orderOut(nil)
    }

    /// 开关失败回弹（控制器在 setAudioEnabled 抛错时调用）。
    func setAudioSwitch(_ on: Bool) {
        audioSwitch.state = on ? .on : .off
    }

    func setFullscreenSwitch(_ on: Bool) {
        fullscreenSwitch.state = on ? .on : .off
    }

    // MARK: - 构建辅助（y 为 content 坐标、卡片顶边；返回下一段起始 y）

    private func sectionCaption(_ text: String, y: CGFloat) -> CGFloat {
        let l = NSTextField(labelWithString: text)
        l.font = Theme.caption()
        l.textColor = Theme.text2
        l.frame = NSRect(x: 22, y: y - 15, width: 300, height: 15)
        content.addSubview(l)
        return y - 15 - 6
    }

    /// 会话信息卡：4 行只读（键 text2 左、值 text 右对齐截断）。
    private func infoCard(top: CGFloat) -> CGFloat {
        let rows: [(String, String)] = [("主机", "—"), ("会话 ID", "—"),
                                        ("epoch", "—"), ("核心版本", "—")]
        let cardH: CGFloat = 12 + CGFloat(rows.count) * rowH
        let card = NSView(frame: NSRect(x: 20, y: top - cardH, width: cardW, height: cardH))
        card.wantsLayer = true
        card.layer?.cornerRadius = 12
        card.layer?.backgroundColor = Theme.surface.cgColor
        content.addSubview(card)
        infoValues.removeAll()
        for (i, row) in rows.enumerated() {
            let rowTop = 10 + CGFloat(i) * rowH
            let key = NSTextField(labelWithString: row.0)
            key.font = Theme.caption()
            key.textColor = Theme.text2
            key.frame = NSRect(x: 12, y: cardH - rowTop - rowH + (rowH - 16) / 2,
                               width: 110, height: 16)
            card.addSubview(key)
            let val = NSTextField(labelWithString: row.1)
            val.font = Theme.body()
            val.textColor = Theme.text
            val.alignment = .right
            val.lineBreakMode = .byTruncatingTail
            val.frame = NSRect(x: 130, y: key.frame.origin.y,
                               width: cardW - 130 - 12, height: 16)
            card.addSubview(val)
            infoValues.append(val)
        }
        return top - cardH - 12
    }

    /// 开关/勾选行卡片：键 text 左 + 控件右（键为空串 = 控件整行，如勾选项）。
    @discardableResult
    private func toggleCard(top: CGFloat, rows: [(String, NSView, CGFloat)]) -> CGFloat {
        // reduce 初值显式 CGFloat（盲写保守：不依赖字面量类型推断）。
        let cardH: CGFloat = 12 + rows.reduce(CGFloat(0)) { $0 + $1.2 }
        let card = NSView(frame: NSRect(x: 20, y: top - cardH, width: cardW, height: cardH))
        card.wantsLayer = true
        card.layer?.cornerRadius = 12
        card.layer?.backgroundColor = Theme.surface.cgColor
        content.addSubview(card)
        var offset: CGFloat = 0
        for row in rows {
            let h = row.2
            let rowTop = 10 + offset
            offset += h
            let control = row.1
            // v3：按键控件类型预留宽度（NSSwitch 70 / NSSegmentedControl 190 /
            // HomeBackgroundRowView 260）——键标签不压控件。
            let reserved: CGFloat = (control is NSSegmentedControl) ? 190
                : (control is HomeBackgroundRowView) ? 260 : 70
            if !row.0.isEmpty {
                let key = NSTextField(labelWithString: row.0)
                key.font = Theme.body()
                key.textColor = Theme.text
                key.frame = NSRect(x: 12,
                                   y: cardH - rowTop - h + (h - 18) / 2,
                                   width: cardW - 24 - reserved, height: 18)
                card.addSubview(key)
            }
            var sz = control.intrinsicContentSize
            if sz.width < 10 || sz.height < 10 {
                // intrinsic 未就绪（盲写兜底）：按控件类型给显式尺寸。
                sz = (control is NSSwitch) ? NSSize(width: 44, height: 24)
                   : (control is NSSegmentedControl) ? NSSize(width: 180, height: 24)
                                                     : NSSize(width: cardW - 24, height: 20)
            }
            control.frame = NSRect(
                x: cardW - 12 - sz.width,
                y: cardH - rowTop - h + (h - sz.height) / 2,
                width: sz.width, height: sz.height)
            card.addSubview(control)
        }
        return top - cardH - 12
    }

    // MARK: - 动作

    @objc private func audioToggled(_ sender: NSSwitch) {
        onAudioToggled?(sender.state == .on)
    }

    @objc private func fullscreenToggled(_ sender: NSSwitch) {
        onFullscreenToggled?(sender.state == .on)
    }

    @objc private func statsToggled(_ sender: NSSwitch) {
        onStatsToggled?(sender.state == .on)
    }

    @objc private func themeChanged(_ sender: NSSegmentedControl) {
        guard let choice = ThemeChoice(rawValue: sender.selectedSegment) else { return }
        onThemeChanged?(choice)
    }

    @objc private func autoToggled(_ sender: NSButton) {
        onAutoRefreshToggled?(sender.state == .on)
    }

    @objc private func closeTapped(_ sender: Any?) {
        onClose?()
    }
}