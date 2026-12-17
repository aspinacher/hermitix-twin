// P10 一期 §1 色板 + §2 字体层级（唯一事实源 = docs/design/UI-moonlight-style.md）。
// 深色 only（v1 不做浅色主题）；全部颜色 sRGB 硬编码。盲写注意：若首编/真机出现
// 色偏，对照规范 §1 表值核对（README 首编检查清单第 11 条起为本轮增量）。
import AppKit

enum Theme {
    // MARK: - §1 色板（仅深色）
    static let bg = c(0x141414)          // 窗口/根背景
    static let surface = c(0x1F1F1F)     // 卡片/面板
    static let elevated = c(0x2A2A2A)    // hover/选中、overlay 底
    static let accent = c(0x8B7CF6)      // 主按钮/选中/焦点环（v2 §1：蓝→紫）
    static let accentDim = c(0x6E5FD0)   // 按下态（AppTile 占位砖，二期；v2 紫）
    static let text = c(0xF2F2F2)        // 主文字
    static let text2 = c(0x9E9E9E)       // 次文字
    static let danger = c(0xE5534B)      // 断开/错误
    static let success = c(0x57AB5A)     // 已连接/运行点
    static let warn = c(0xD9A03C)        // 警告

    /// sRGB 0xRRGGBB → NSColor（默认不透明；alpha 参数供 overlay 底 88% 等半透用）。
    static func c(_ hex: UInt32, _ alpha: CGFloat = 1.0) -> NSColor {
        return NSColor(srgbRed: CGFloat((hex >> 16) & 0xFF) / 255.0,
                       green: CGFloat((hex >> 8) & 0xFF) / 255.0,
                       blue: CGFloat(hex & 0xFF) / 255.0,
                       alpha: alpha)
    }

    // MARK: - §2 字体层级（系统字体；H1 22 semibold / 卡片标题 15-16 medium /
    // 正文 13-14 regular / 辅助 11-12 text2 / PIN 24-28 等宽数字）
    static func h1() -> NSFont { NSFont.systemFont(ofSize: 22, weight: .semibold) }
    static func cardTitle() -> NSFont { NSFont.systemFont(ofSize: 15, weight: .medium) }
    static func panelTitle() -> NSFont { NSFont.systemFont(ofSize: 16, weight: .semibold) }
    static func body() -> NSFont { NSFont.systemFont(ofSize: 13) }
    static func caption() -> NSFont { NSFont.systemFont(ofSize: 11.5) }
    /// PIN 输入：24-28 等宽数字（§2）。
    static func pinFont() -> NSFont { NSFont.monospacedSystemFont(ofSize: 26, weight: .medium) }
}