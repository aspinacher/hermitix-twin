// 首页背景图片（spec §3.6 v3.1，用户要求 2026-12-17「需要支持自定义背景图片」）。
// 与 twin background.rs（d73f592）/ android HomeBackground.kt（4a00fbb）同语义三套一致：
// - 存储（HomeBackgroundStore）：选中后**复制**入应用数据目录
//   `home-background.<原扩展名>`（~/Library/Application Support/HermitixTwin——与 identityDir
//   同目录；原路径失效不影响；占用≈单图）；持久化 = **以文件存在为准**（无 UserDefaults/
//   config 字段；清除 = 删文件）。同干多文件按名排序取首条（同 twin image_path_in）。
// - 渲染（HomeBackgroundView/HomeBackground）：浏览页 browseContainer 最底子视图——cover
//   语义（等比填满、居中裁切；draw(_:) 自绘 = CSS background-size: cover / android centerCrop
//   同语义）+ scrim 可读保护（Theme.homeScrim 随活动板：浅白 45% / 深黑 45%）。卡片/控件
//   维持既有 palette 色（图片只影响裸背景区）。无图 = 层隐藏 = 现状 palette 背景直出
//   （零回归——同 android GONE / twin 空 CSS）。
// - 入口（HomeBackgroundRowView）：设置「通用」组背景图片行——状态标签 + 选择图片…/清除
//   （自足反馈，android SettingsDialogFragment 同口径——不占 StatusPill 接线）；文件选择 =
//   NSOpenPanel（runModal——borderless 子窗 sheet 不可靠，首编清单第 22 条；取消 = 静默，
//   twin response≠Ok 同口径）。
// - 主题联动：scrim 随板（Theme.applyTheme → HomeBackground.applyTheme → needsDisplay）；
//   图片层不变（亮暗双板共用同一图片——spec §3.6）。
//
// 盲写注意：① UTType 标识符 .png/.jpeg/.bmp/.webP（macOS 11+）——报错删 allowedContentTypes
//   行（对话框全文件、install 验扩展名）；② NSImage(contentsOfFile:) 无降采样（android 有
//   inSampleSize——macOS v1 从简，大图可能慢/内存高）；③ cover = max 缩放居中裁切（自绘，
//   不用 CALayer contentsGravity——失败模式更少）。详见 README-P10 A.8 首编清单 22/23 条。
import AppKit
import UniformTypeIdentifiers

/// §3.6 存储口径：home-background.* 文件存在 = 单一事实源（同 twin HomeBackgroundStore 语义）。
enum HomeBackgroundStore {
    /// 背景图片文件名干（固定；扩展名随原文件，spec §3.6 `home-background.*`）。
    static let fileStem = "home-background"

    /// 应用数据目录（与 identityDir 同目录——ShellController.startConnect 用同一路径）。
    static var appDir: URL {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("HermitixTwin", isDirectory: true)
    }

    /// 当前生效背景图片（appDir home-background.*；多条按名排序取首条；非文件条目剔除）。
    static func imageFile() -> URL? {
        let prefix = fileStem + "."
        let fm = FileManager.default
        guard let names = try? fm.contentsOfDirectory(atPath: appDir.path) else { return nil }
        let matched = names.filter { name in
            guard name.hasPrefix(prefix) else { return false }
            var isDir: ObjCBool = false
            let p = appDir.appendingPathComponent(name)
            return fm.fileExists(atPath: p.path, isDirectory: &isDir) && !isDir.boolValue
        }.sorted()
        return matched.first.map { appDir.appendingPathComponent($0) }
    }

    /// 选中 → 复制入 `home-background.<原扩展名>`（spec §3.6 存储口径；同 twin install_in：
    /// 先清旧、只允许一张背景图；复制非移动——源路径失效不影响）。源缺失/无扩展名/复制
    /// 失败 → 抛错（中文原因；设置行自足反馈，android onPicked 同口径）。
    static func install(src: URL) throws -> URL {
        let fm = FileManager.default
        var isDir: ObjCBool = false
        guard fm.fileExists(atPath: src.path, isDirectory: &isDir), !isDir.boolValue else {
            throw HomeBackgroundError(message: "源图片文件不存在（可能已被移动或删除）")
        }
        let ext = src.pathExtension.lowercased()
        guard !ext.isEmpty else {
            throw HomeBackgroundError(message: "源图片文件没有扩展名，无法判定图片格式（请选择 png/jpg/bmp/webp 图片）")
        }
        try fm.createDirectory(at: appDir, withIntermediateDirectories: true)
        if let old = imageFile() { try? fm.removeItem(at: old) }
        let target = appDir.appendingPathComponent("\(fileStem).\(ext)")
        try? fm.removeItem(at: target) // 同干旧文件残留兜底（copyItem 目的存在即抛错）
        try fm.copyItem(at: src, to: target)
        return target
    }

    /// 清除 = 删除背景图片文件（spec §3.6：持久化以文件存在为准，无配置可写）。
    /// 返回是否删掉了文件（无图 = false，UI 层按「未设置」提示，不当错误——同 twin clear）。
    @discardableResult
    static func clear() -> Bool {
        guard let f = imageFile() else { return false }
        do {
            try FileManager.default.removeItem(at: f)
            return true
        } catch {
            return false
        }
    }
}

/// 背景错误（中文原因直出——twin io::Error / android IllegalStateException 同口径）。
struct HomeBackgroundError: Error {
    let message: String
}

/// 首页背景渲染层（唯一挂载点 = 浏览页 browseContainer 最底子视图；spec §3.6 范围 = 首页/
/// 浏览页——流化页/应用网格页不挂：层在 browseContainer 内随页隐藏）。cover 自绘：
/// scale = max(宽比, 高比) 等比填满、居中（超出 bounds 部分裁切）。scrim 同 draw 画在图后
/// （= 图上）——主题切换后 setNeedsDisplay 生效（Theme.homeScrim 读当前板）。
final class HomeBackgroundView: NSView {
    var image: NSImage? {
        didSet {
            needsDisplay = true
            isHidden = (image == nil)
        }
    }

    /// 窗口改尺寸（autoresizing frame 变化）→ 重绘（cover 矩形按新 bounds 重算）。
    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        needsDisplay = true
    }

    override func draw(_ dirtyRect: NSRect) {
        guard let image = image else { return }
        let b = bounds
        let iw = image.size.width
        let ih = image.size.height
        guard b.width > 0, b.height > 0, iw > 0, ih > 0 else { return }
        // cover：等比缩放填满、居中裁切（CSS background-size: cover / android centerCrop 同语义）。
        let scale = max(b.width / iw, b.height / ih)
        let w = iw * scale
        let h = ih * scale
        let rect = NSRect(x: (b.width - w) / 2, y: (b.height - h) / 2, width: w, height: h)
        image.draw(in: rect, from: NSZeroRect, operation: .copy, fraction: 1.0)
        // scrim 可读保护（spec §3.6：浅板白 45% / 深板黑 45%；画在图后 = 图上）。
        Theme.homeScrim.setFill()
        b.fill()
    }
}

/// 背景物化入口（唯一）：启动重放（buildUI installLayer）+ 设置行选择/清除（apply）+
/// 主题切换（applyTheme）。层引用静态持有——ShellController 接线足迹 = 1 行（buildUI
/// installLayer），其余全部自足于本文件（FFIError.swift 拆分先例——800 行上限纪律）。
enum HomeBackground {
    /// 当前渲染层（installLayer 建；启动前 nil）。
    static var layerView: HomeBackgroundView?

    /// 启动接线：建层插为容器最底子视图（header/列表滚动区之后），重放当前文件。
    static func installLayer(into container: NSView) {
        let v = layerView ?? HomeBackgroundView(frame: container.bounds)
        layerView = v
        v.frame = container.bounds
        v.autoresizingMask = [.width, .height]
        if let first = container.subviews.first {
            container.addSubview(v, positioned: .below, relativeTo: first)
        } else {
            container.addSubview(v)
        }
        apply()
    }

    /// （重）物化：文件存在为单一事实源——有图 = 加载上屏，无图/解码失败 = 隐藏（零回归）。
    static func apply() {
        guard let v = layerView else { return }
        guard let file = HomeBackgroundStore.imageFile() else {
            v.image = nil
            return
        }
        if let img = NSImage(contentsOfFile: file.path) {
            v.image = img
        } else {
            NSLog("HermitixShell 首页背景解码失败: \(file.lastPathComponent)")
            v.image = nil
        }
    }

    /// 主题切换：scrim 随活动板（重绘生效；文件判定不变——主题不动图片）。
    static func applyTheme() {
        layerView?.needsDisplay = true
    }
}

/// §3.6 设置「通用」组背景图片行：状态标签（左，截断）+ 选择图片…/清除（右）。
/// 固定尺寸 260×26（SettingsPanel.toggleCard 按 intrinsicContentSize 消费；reserved 同值）。
/// 自足反馈（android SettingsDialogFragment 同口径）：选择成功 → 「已设置：文件名」；
/// 失败 → 「设置失败：原因」；清除/无图 → 「未设置（使用主题背景色）」。状态行 = 唯一
/// 反馈面，不占 StatusPill 接线。清除钮敏感态 = 文件存在（twin bg_clear_btn 同语义）。
final class HomeBackgroundRowView: NSView {
    private let statusLabel = NSTextField(labelWithString: "")
    private let pickButton = NSButton(title: "选择图片…", target: nil, action: nil)
    private let clearButton = NSButton(title: "清除", target: nil, action: nil)

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        statusLabel.font = Theme.caption()
        statusLabel.textColor = Theme.text2
        statusLabel.lineBreakMode = .byTruncatingTail
        addSubview(statusLabel)
        pickButton.bezelStyle = .rounded
        pickButton.target = self
        pickButton.action = #selector(pickTapped)
        addSubview(pickButton)
        clearButton.bezelStyle = .rounded
        clearButton.target = self
        clearButton.action = #selector(clearTapped)
        addSubview(clearButton)
        relayout()
        refresh()
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override var intrinsicContentSize: NSSize { NSSize(width: 260, height: 26) }

    /// 固定布局（尺寸 = intrinsic，不依赖外部 frame）：状态左 / 清除右 / 选择居中。
    private func relayout() {
        let clearW: CGFloat = 56
        let pickW: CGFloat = 90
        let gap: CGFloat = 6
        clearButton.frame = NSRect(x: 260 - clearW, y: 1, width: clearW, height: 24)
        pickButton.frame = NSRect(x: 260 - clearW - gap - pickW, y: 1, width: pickW, height: 24)
        statusLabel.frame = NSRect(x: 0, y: 5,
                                   width: max(260 - clearW - gap - pickW - gap, 40), height: 16)
    }

    /// 状态刷新：文件存在为单一事实源（建页/选择/清除各刷一次——同 twin bg_refresh）。
    func refresh() {
        if let name = HomeBackgroundStore.imageFile()?.lastPathComponent {
            statusLabel.stringValue = "已设置：\(name)"
            clearButton.isEnabled = true
        } else {
            statusLabel.stringValue = "未设置（使用主题背景色）"
            clearButton.isEnabled = false
        }
    }

    /// 选择图片：NSOpenPanel（runModal——应用模态；borderless 子窗 sheet 不可靠，清单 22）。
    /// 取消 = 静默（twin response≠Ok 同口径）。安装成功 → 状态 + 首页层重物化；失败 → 状态行报错。
    @objc private func pickTapped() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        panel.title = "选择背景图片"
        // 过滤同 twin IMAGE_PATTERNS（png/jpg/jpeg/bmp/webp；UTType 静态成员 macOS 11+）。
        // 首编报错 → 删此行（对话框全文件、install 验扩展名）——清单 22 条。
        panel.allowedContentTypes = [.png, .jpeg, .bmp, .webP]
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do {
            let target = try HomeBackgroundStore.install(src: url)
            refresh()
            HomeBackground.apply()
            NSLog("HermitixShell 首页背景 installed: \(target.lastPathComponent)")
        } catch {
            let msg = (error as? HomeBackgroundError)?.message ?? error.localizedDescription
            statusLabel.stringValue = "设置失败：\(msg)"
        }
    }

    /// 清除 = 删文件（无图 = false 不当错误——twin clear 同口径）+ 首页层重物化（回 palette 底）。
    @objc private func clearTapped() {
        HomeBackgroundStore.clear()
        refresh()
        HomeBackground.apply()
    }
}
