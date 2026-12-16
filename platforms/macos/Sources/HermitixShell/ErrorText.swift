// HermitixFfiError → 用户话术。语义循鸿蒙 demo（platforms/harmony/examples/
// hermitix_client_demo.ets）：0x1003 配对码不一致可立即重试 / Network 连接超时
// 查防火墙 / Discovery 失败单独提示。
// 变体名 ↔ 码口径的唯一真相源 = crates/hermitix-core/src/error_codes.rs（R-12）；
// 壳层按变体分流（UDL [Error] 语义），code 仅展示用。
import Foundation

enum ErrorText {
    /// 稳定错误码的展示形式（0x1003 等）。
    static func hex(_ code: UInt16) -> String {
        return String(format: "0x%04X", code)
    }

    /// context：「连接」「发现」「启动媒体」等操作名，用于区分同一错误家族的不同场景。
    static func describe(_ error: HermitixFfiError, context: String) -> String {
        switch error {
        case .InvalidArgument(let code, let message):
            return "\(context)失败（0x\(hex(code))）：\(message)——请检查地址/配对码",
        case .Protocol(let code, let message):
            return "\(context)失败（0x\(hex(code))）：协议错误 \(message)；若涉及组合键/触摸，可能为对端协议版本 < v2",
        case .Capture(let code, let message):
            return "\(context)失败（0x\(hex(code))）：捕获错误 \(message)",
        case .Encode(let code, let message):
            return "\(context)失败（0x\(hex(code))）：编码错误 \(message)",
        case .Decode(let code, let message):
            return "\(context)失败（0x\(hex(code))）：解码错误 \(message)",
        case .Media(let code, let message):
            return "\(context)失败（0x\(hex(code))）：媒体子系统错误 \(message)",
        case .Config(let code, let message):
            return "\(context)失败（0x\(hex(code))）：配置错误 \(message)",
        case .Discovery(let code, let message):
            return "设备发现失败（0x\(hex(code))）：\(message)——检查主机 mDNS 与本机防火墙",
        case .Input(let code, let message):
            return "\(context)失败（0x\(hex(code))）：输入注入错误 \(message)",
        case .Network(let code, let message):
            return "\(context)超时/不可达（0x\(hex(code))）：\(message)——检查主机共享是否开启、防火墙是否放行",
        case .PinMismatch(let code, _):
            // 0x1003：码错可立即重试（与 PinLocked「须等待」严格区分，F-DIS-004）。
            return "配对码不一致（0x\(hex(code))）：请核对主机大字展示的 6 位码（可立即重试）",
        case .PinLocked(_, let message):
            // message 已含「N 秒后可再试」（Rust 侧拼装），直接展示。
            return message
        case .TrustRevoked(let code, let message):
            return "互信已撤销（0x\(hex(code))）：请在主机端重新配对——\(message)",
        }
    }
}
