// P10 v3 双板（spec v3 §1.1/§1.2/§3.4；用户裁决 2026-12-17：整个界面都是黑色的看着
// 太难受了 → **默认=浅色**）。唯一事实源 = docs/design/UI-moonlight-style.md：浅色板 =
// §1.1 基准值（柔和暖白低眩光）；暗板 = v2 §1 表值原样保留。全部 UI 颜色消费点
// （HostTileView/HostListView/AppGridView/StreamingOverlay/SettingsPanel/PairingCard/StatusPill/
// ShellController/HomeBackground）只读 Theme.*——本文件 = 全壳唯一色值定义点（grep 复核：本文件之外
// 零 6 位 hex 字面量；videoFocusView 黑底=视频 letterbox 语义保留，非主题色）。
//
// 盲写注意：① NSApp.appearance 三态 = aqua/darkAqua/nil（nil=跟随系统）；
// NSAppearance(named:) optional 跳过循原 main.swift 模式；② 跟随系统期运行时系统外观
// 变化由 ThemeAppearanceProxy.viewDidChangeEffectiveAppearance 兜底（README 首编清单
// 第 19 条）；③ 首编/真机色偏对照 §1.1/§1 表值核对。
import AppKit

/// 主题选择（spec §1.2 v3）：浅色/深色/跟随系统。UserDefaults 键 `themeChoice`
///（循 showOverlayStats 先例）；键缺失 = integer 0 = light 默认（用户裁决）。
enum ThemeChoice: Int {
    case light = 0   // 默认（柔和暖白低眩光）
    case dark = 1    // = v2 暗板值原样保留
    case auto = 2    // 跟随系统（palette 按 effectiveAppearance 解析）

    static let defaultsKey = "themeChoice"

    /// 设置主题行/状态话术标签（§3.4；分段顺序 = rawValue 顺序）。
    var label: String {
        switch self {
        case .light: return "浅色"
        case .dark: return "深色"
        case .auto: return "跟随系统"
        }
    }

    init(stored: Int) { self = ThemeChoice(rawValue: stored) ?? .light }
}

/// 一套色板。暗板 = v2 §1 表值原样保留；新角色（bgSubtle/border/accentText/
/// selectedTint）暗板无 v2 对应 → 同族推导值：bgSubtle 居 bg 与 surface 之间、
/// border = elevated、accentText = accent、selectedTint = elevated（与既有
/// 「active 底 = elevated」消费语义一致）。
/// v3.1 增量（§3.6 校准波）：isDark = 板身份（homeScrim 消费）；borderStrong = 强描边
///（亮 §1.1 0xD5D2CA / 暗 0x3D3D3D——twin theme.rs 同值；StatusPill 1px 描边用）。
struct Palette {
    let isDark: Bool
    let bg: NSColor
    let bgSubtle: NSColor
    let surface: NSColor
    let elevated: NSColor
    let border: NSColor
    let borderStrong: NSColor
    let text: NSColor
    let text2: NSColor
    let accent: NSColor
    let accentText: NSColor
    let accentDim: NSColor
    let selectedTint: NSColor
    let danger: NSColor
    let success: NSColor
    let warn: NSColor

    /// v2 暗板（§1 表值原样保留 + 新角色推导值）。
    static let dark = Palette(
        isDark: true,
        bg: Theme.c(0x141414), bgSubtle: Theme.c(0x1A1A1A), surface: Theme.c(0x1F1F1F),
        elevated: Theme.c(0x2A2A2A), border: Theme.c(0x2A2A2A),
        borderStrong: Theme.c(0x3D3D3D),
        text: Theme.c(0xF2F2F2), text2: Theme.c(0x9E9E9E),
        accent: Theme.c(0x8B7CF6), accentText: Theme.c(0x8B7CF6),
        accentDim: Theme.c(0x6E5FD0), selectedTint: Theme.c(0x2A2A2A),
        danger: Theme.c(0xE5534B), success: Theme.c(0x57AB5A), warn: Theme.c(0xD9A03C))

    /// v3 浅色板（§1.1 基准值；默认板）。
    static let light = Palette(
        isDark: false,
        bg: Theme.c(0xF7F6F3), bgSubtle: Theme.c(0xEFEEEA), surface: Theme.c(0xFFFFFF),
        elevated: Theme.c(0xECEBE7), border: Theme.c(0xE3E1DB),
        borderStrong: Theme.c(0xD5D2CA),
        text: Theme.c(0x1F1E1C), text2: Theme.c(0x6B6862),
        accent: Theme.c(0x8B7CF6), accentText: Theme.c(0x6354C9),
        accentDim: Theme.c(0x6E5FD0), selectedTint: Theme.c(0xEEEBFC),
        // danger 校准 2026-12-17（三端校准 wave——twin c7b282e / android 835e721 同值）：
        // 旧 0xD9433B 白底 4.36 / #F7F6F3 底 4.03 不过 WCAG AA 4.5 → 新 0xCC3E37 白底 4.87 /
        // #F7F6F3 底 4.51（保色相 ΔH 0.22°；复跑 = .localdata/calib-contrast/verify.mjs）；
        // 暗板 0xE5534B 不动（暗底亮字另口径）。
        danger: Theme.c(0xCC3E37), success: Theme.c(0x4A9B52), warn: Theme.c(0xB8862E))

    /// 跟随系统：按当前 effective appearance 选板（外观未就绪时保守=浅色）。
    static func systemResolved() -> Palette {
        let best = NSApplication.shared.effectiveAppearance.bestMatch(from: [.aqua, .darkAqua])
        return best == .darkAqua ? dark : light
    }
}

/// 主题统一入口：全部消费点只读下方计算属性——换板即对所有「重读点」生效；已物化
/// 视图（layer cgColor 快照）经 onChange → ShellController.applyTheme 重着色
///（编排扩展见本文件末尾；设置面板自身走整体重建）。
enum Theme {
    private static var current: Palette = .light

    /// 当前色板（重着色编排/诊断读此）。
    static var palette: Palette { current }

    /// 持久化选择（键缺失 = 浅色默认——UserDefaults.integer 缺省 0 = ThemeChoice.light）。
    static var choice: ThemeChoice {
        ThemeChoice(stored: UserDefaults.standard.integer(forKey: ThemeChoice.defaultsKey))
    }

    /// 物化 UI 重着色回调（ShellController.start 接线；启动前 nil）。
    static var onChange: (() -> Void)?

    /// 切换/启动入口：持久化 + palette 重解析 + NSApp.appearance 三态 + 通知重着色。
    static func apply(_ newChoice: ThemeChoice) {
        UserDefaults.standard.set(newChoice.rawValue, forKey: ThemeChoice.defaultsKey)
        refresh()
        applyAppearance(newChoice)
        onChange?()
    }

    /// 仅重解析 palette（不持久化、不动外观）——跟随系统期系统外观变化用。
    static func refresh() {
        switch choice {
        case .light: current = .light
        case .dark: current = .dark
        case .auto: current = Palette.systemResolved()
        }
    }

    /// appearance 三态：浅色=aqua / 深色=darkAqua / 跟随系统=nil（系统默认）。
    /// NSAppearance(named:) 返回 optional（极老系统）→ 跳过（窗口 backgroundColor 仍生效）。
    private static func applyAppearance(_ c: ThemeChoice) {
        let app = NSApplication.shared
        switch c {
        case .light:
            if let aqua = NSAppearance(named: .aqua) { app.appearance = aqua }
        case .dark:
            if let dark = NSAppearance(named: .darkAqua) { app.appearance = dark }
        case .auto:
            app.appearance = nil
        }
    }

    // MARK: - 色值入口（v2 名保留、值随当前板；全部消费点只读这些）

    static var bg: NSColor { palette.bg }                     // 窗口/根背景
    static var bgSubtle: NSColor { palette.bgSubtle }         // 次级底（预留）
    static var surface: NSColor { palette.surface }           // 卡片/面板
    static var elevated: NSColor { palette.elevated }         // hover/选中、overlay 底
    static var border: NSColor { palette.border }             // 描边/分隔（预留）
    static var borderStrong: NSColor { palette.borderStrong } // 强描边（StatusPill 1px——§3.6 校准波；twin 同值）
    static var text: NSColor { palette.text }                 // 主文字
    static var text2: NSColor { palette.text2 }               // 次文字
    static var accent: NSColor { palette.accent }             // 大元素/选中（v2 紫，品牌一致）
    static var accentText: NSColor { palette.accentText }     // 文字级 accent（§1.1 浅 #6354C9）
    static var accentDim: NSColor { palette.accentDim }       // 按下态/占位砖
    static var selectedTint: NSColor { palette.selectedTint } // 选中底 tint（预留）
    static var danger: NSColor { palette.danger }             // 断开/错误
    static var success: NSColor { palette.success }           // 已连接/运行点
    static var warn: NSColor { palette.warn }                 // 警告

    /// §3.6 首页背景 scrim：浅板白 45% / 深板黑 45%（随活动板；与 twin
    /// rgba(255,255,255,0.45)/rgba(0,0,0,0.45) / android home_scrim #73FFFFFF/#73000000
    /// 同值——纯白/黑非 palette 角色色）。
    static var homeScrim: NSColor {
        palette.isDark ? NSColor.black.withAlphaComponent(0.45)
                       : NSColor.white.withAlphaComponent(0.45)
    }

    /// sRGB 0xRRGGBB → NSColor（v1 原签名保留；alpha 供 overlay 底 88% 等半透用）。
    static func c(_ hex: UInt32, _ alpha: CGFloat = 1.0) -> NSColor {
        return NSColor(srgbRed: CGFloat((hex >> 16) & 0xFF) / 255.0,
                       green: CGFloat((hex >> 8) & 0xFF) / 255.0,
                       blue: CGFloat(hex & 0xFF) / 255.0,
                       alpha: alpha)
    }

    // MARK: - §2 字体层级（v1 不变；系统字体；H1 22 semibold / 卡片标题 15-16 medium /
    // 正文 13-14 regular / 辅助 11-12 text2 / PIN 24-28 等宽数字）
    static func h1() -> NSFont { NSFont.systemFont(ofSize: 22, weight: .semibold) }
    static func cardTitle() -> NSFont { NSFont.systemFont(ofSize: 15, weight: .medium) }
    static func panelTitle() -> NSFont { NSFont.systemFont(ofSize: 16, weight: .semibold) }
    static func body() -> NSFont { NSFont.systemFont(ofSize: 13) }
    static func caption() -> NSFont { NSFont.systemFont(ofSize: 11.5) }
    /// PIN 输入：24-28 等宽数字（§2）。
    static func pinFont() -> NSFont { NSFont.monospacedSystemFont(ofSize: 26, weight: .medium) }
}

/// 跟随系统外观代理：系统外观变化 → viewDidChangeEffectiveAppearance 触发（buildUI
/// 加零尺寸代理视图到主窗 contentView）。浅色/深色模式在 themeAppearanceChanged 内
/// guard 跳过（显式切换已由 Theme.apply 的 onChange 覆盖，避免双重重着色）。
final class ThemeAppearanceProxy: NSView {
    var onChange: (() -> Void)?

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        onChange?()
    }
}

// MARK: - v3 物化 UI 重着色编排（Theme.onChange / 外观代理触发；自 ShellController.swift
// 拆出——800 行上限纪律；消费的 7 个 UI 属性已放开 private 为 internal，语义不变）

extension ShellController {
    /// 主题切换（或跟随系统期系统外观变化）：重着色全部已物化视图。设置面板不在此列——
    /// 由 openSettings 主题回调整体重建（全部视图重读当前色板）。
    func applyTheme() {
        window?.backgroundColor = Theme.bg
        headerTitle.textColor = Theme.text
        coreVersionLabel.textColor = Theme.text2
        placeholderLabel.textColor = Theme.text2
        gridView.applyTheme()
        deviceListView?.applyTheme()
        gridPage.applyTheme()
        overlay.applyTheme()
        statusPill.applyTheme()
        HomeBackground.applyTheme()
    }

    /// 跟随系统：系统外观变化 → 重解析 palette + 重着色（guard：仅 auto 模式有意义）。
    func themeAppearanceChanged() {
        guard Theme.choice == .auto else { return }
        Theme.refresh()
        applyTheme()
    }
}
