// Hermitix Twin — macOS Swift 壳入口（P8）。
// 注意：本壳为盲写（本机无 Swift 工具链），未经编译/实测——预期首编有错，
// 请把错误清单发回主会话迭代（详见 platforms/macos/README.md 首编检查清单）。
import AppKit

// App 入口：SwiftPM 可执行包没有 Info.plist/main nib，须手工搭 NSApplication。
final class AppDelegate: NSObject, NSApplicationDelegate {
    private var controller: ShellController?

    func applicationDidFinishLaunching(_ notification: Notification) {
        // v3 §1.2：启动恢复主题（键缺失=浅色默认——用户裁决 2026-12-17）。
        Theme.apply(Theme.choice)
        let c = ShellController()
        controller = c
        c.start()
    }

    // 关窗即退出（v1 单窗壳）。windowWillClose 里做 stopMedia 清理。
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        return true
    }
}

let app = NSApplication.shared
let delegate = AppDelegate()
app.delegate = delegate
// .regular：Dock 显示并前台（窗口型应用）。
app.setActivationPolicy(.regular)
// P10 v3 双板（规范 §1.1/§1.2）：NSApp.appearance 三态（aqua/darkAqua/nil=跟随系统）
// 由 Theme.apply 统一管理（启动恢复 + 设置面板主题行）；optional 跳过模式循原样。
// 二审 MINOR#1：ignoringOtherApps 在 macOS 14 弃用（仅警告）——按版本分支。
if #available(macOS 14, *) {
    app.activate()
} else {
    app.activate(ignoringOtherApps: true)
}
app.run()
