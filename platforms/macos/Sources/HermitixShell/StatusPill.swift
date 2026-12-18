// StatusPill（P10 一期 §3.5；§3.6 校准波 +1px 描边）：底部居中 pill（elevated 底 + text +
// 1px borderStrong 描边——twin theme.rs .status-pill 同构、两板值见 Theme.swift borderStrong），
// 3-4s 自隐；
// 错误类可驻留到下一次状态更新。替换 v1 底部状态文本行——setStatus 话术入口不变，
// 全部既有文案经 ShellController.setStatus 原样落这里。不用系统级弹窗（§3.5）。
//
// 盲写注意：换行标签高度用 preferredMaxLayoutWidth + sizeToFit 估算，宽度触顶时用
// cell.cellSize(forBounds:) 兜底重算——见 README 首编检查清单第 15 条。
import AppKit

final class StatusPill: NSView {
    private let label: NSTextField
    private var hideTimer: Timer?
    private let maxWidth: CGFloat = 720

    override init(frame frameRect: NSRect) {
        label = NSTextField(wrappingLabelWithString: "")
        super.init(frame: frameRect)
        wantsLayer = true
        layer?.cornerRadius = 5
        layer?.backgroundColor = Theme.elevated.cgColor
        // §3.6 校准波（twin 64fcbe2 同构）：1px borderStrong 描边——pill 为瞬态提示、文字
        // 承载可感知性，不硬凑 3:1（twin 防回流断言同精神；verify 脚本钉死）。
        layer?.borderWidth = 1
        layer?.borderColor = Theme.borderStrong.cgColor
        label.font = Theme.body()
        label.textColor = Theme.text
        label.alignment = .center
        label.isSelectable = false
        addSubview(label)
        isHidden = true
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    /// 显示状态。persistent = 错误/关键会话事件（驻留到下次状态，§3.5「可驻留到下次
    /// 操作」的实现口径，见 README 修订记录 D10）；否则 3.5s 自隐。主线程专用。
    func show(_ text: String, persistent: Bool = false) {
        guard let sup = superview else { return }
        hideTimer?.invalidate()
        hideTimer = nil
        label.preferredMaxLayoutWidth = maxWidth
        label.stringValue = text
        label.sizeToFit()
        var lw = min(ceil(label.frame.width), maxWidth)
        var lh = ceil(label.frame.height)
        if label.frame.width >= maxWidth {
            // 宽度触顶：按上限宽度重算换行高度（sizeToFit 结果可能未完全按上限折行）。
            let size = label.cell?.cellSize(
                forBounds: NSRect(x: 0, y: 0, width: maxWidth, height: .greatestFiniteMagnitude))
            if let size = size { lh = max(lh, ceil(size.height)) }
        }
        let padX: CGFloat = 18
        let padY: CGFloat = 8
        let w = lw + padX * 2
        let h = lh + padY * 2
        // 底部居中；窗口改尺寸时靠 autoresizing 边距保持居中。
        autoresizingMask = [.minXMargin, .maxXMargin, .maxYMargin]
        frame = NSRect(x: (sup.bounds.width - w) / 2, y: 16, width: w, height: h)
        label.frame = NSRect(x: padX, y: padY, width: lw, height: lh)
        layer?.cornerRadius = h / 2
        alphaValue = 1
        isHidden = false
        // AppKit 无 bringSubviewToFront/removeSubview（均 UIView/UIKit 专属，CI 两轮实测报 no member）：
        // NSView 无任何子视图排序 API——唯一惯用路径 = self.removeFromSuperview()（NSView
        // 实例方法）再 sup.addSubview(self)（重加 = 最上层）；frame/layer/hidden 等状态随对象保留。
        self.removeFromSuperview()
        sup.addSubview(self)
        if !persistent {
            hideTimer = Timer.scheduledTimer(withTimeInterval: 3.5, repeats: false) { [weak self] _ in
                self?.fadeOut()
            }
        }
    }

    /// v3 双板：主题切换后重着色（控制器 Theme.onChange → applyTheme 调用）。
    func applyTheme() {
        layer?.backgroundColor = Theme.elevated.cgColor
        layer?.borderColor = Theme.borderStrong.cgColor
        label.textColor = Theme.text
    }

    /// 动效克制（§0：≤150ms）：0.12s 淡出后隐藏。
    private func fadeOut() {
        NSAnimationContext.runAnimationGroup({ ctx in
            ctx.duration = 0.12
            self.animator().alphaValue = 0
        }, completionHandler: { [weak self] in
            self?.isHidden = true
            self?.alphaValue = 1
        })
    }

    /// 立即隐藏（关窗等清理路径）。
    func dismiss() {
        hideTimer?.invalidate()
        hideTimer = nil
        isHidden = true
        alphaValue = 1
    }
}
