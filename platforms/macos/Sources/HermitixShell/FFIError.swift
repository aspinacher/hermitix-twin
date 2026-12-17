// 错误收敛辅助（P10 v3 自 ShellController.swift 拆出——800 行上限纪律；语义零改动：
// 任意 Error → HermitixFfiError，非 FFI 错误给泛化 InvalidArgument 展示；
// codeForDisplay = 展示用码。原 private func / private extension → internal（同模块，
// 调用点全在 ShellController.swift，行为不变）。

/// 辅助：把任意 Error 收敛为 HermitixFfiError（非 FFI 错误给泛化 InvalidArgument 展示）。
func asFFIError(_ error: Error) -> HermitixFfiError {
    if let e = error as? HermitixFfiError {
        return e
    }
    return .InvalidArgument(code: 0, message: error.localizedDescription)
}

extension HermitixFfiError {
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
