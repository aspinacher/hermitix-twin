package com.hermitix.twin.shell

import android.os.Handler
import android.os.SystemClock
import android.view.View
import android.widget.TextView
import java.util.Locale

/**
 * P10 §3.2 流化页 overlay 控制器：触摸/动作显示、3s 自动隐藏；顶 = 主机名 + 会话统计小字
 * （v2 §3.2：统计行默认隐藏，「显示统计」开关经 statsEnabled 注入，MainActivity 持久化），
 * 底 = 断开（danger 幽灵）+ 设置 gear（布局在 activity_main，动作由 MainActivity 接线）。
 *
 * 统计口径（D10）：fps = VideoRenderer 上屏帧数 1Hz 差分（≤30fps 上限内）；MB/s = 上屏字节差分；
 * epoch 连接时缓存。仅呈现——不改变任何 FFI/线程语义。
 *
 * 触摸穿透：overlay 根与顶/底栏 clickable=false（布局），非按钮区域触摸落到视频区，
 * InputBridge 输入采集零回归；隐藏 = GONE（按钮不拦触摸）。
 */
class StreamOverlay(
    private val overlay: View,
    private val hostView: TextView,
    private val statsView: TextView,
    private val handler: Handler,
)
{
    private var hideRunnable: Runnable? = null

    /**
     * §3.2 v2：统计行（fps/字节率/epoch）可见性。默认 false（隐藏）；MainActivity 启动时注入
     * 持久值、设置面板「显示统计」开关热切（流化中即时生效）。tick 照常采样——仅控制呈现。
     */
    var statsEnabled: Boolean = false
        set(value) {
            field = value
            statsView.visibility = if (value) View.VISIBLE else View.GONE
        }

    private var lastFrames = 0L
    private var lastBytes = 0L
    private var lastTickMs = 0L
    private var epochText = ""

    /** 连接成功后：设主机名 + epoch，立即显示（3s 后自隐，§3.2「进入后 chrome 3s 自动隐藏」）。 */
    fun onConnected(hostName: String, epoch: ULong) {
        hostView.text = hostName
        epochText = "epoch $epoch"
        lastFrames = 0L
        lastBytes = 0L
        lastTickMs = SystemClock.uptimeMillis()
        statsView.text = "…"
        show()
    }

    /** 视频区触摸/滚轮：显示 overlay 并重置 3s 窗（输入事件仍照常转发，MainActivity 接线）。 */
    fun touch() {
        show()
    }

    /** v0.17.3 遥控适配 B⑥：overlay（含断开/gear）或其子孙是否持焦——MainActivity D-pad 分支判定用。 */
    fun hasFocus(): Boolean = overlay.hasFocus()

    /** v0.17.3 遥控适配 B⑥：自动隐藏（3s 窗尽）回调——MainActivity 以此把焦点交回视频区（输入采集恢复）。
     *  stop()（teardown/销毁）不触发。 */
    var onHidden: (() -> Unit)? = null

    /** 1Hz 统计 tick（MainActivity 会话存活期间驱动）：读 VideoRenderer 累计计数器差分。 */
    fun tickStats(displayedFrames: Long, displayedBytes: Long) {
        val now = SystemClock.uptimeMillis()
        val dtMs = now - lastTickMs
        if (dtMs <= 0L) return
        val fps = (displayedFrames - lastFrames) * 1000.0 / dtMs
        val mbPerSec = (displayedBytes - lastBytes) / (dtMs / 1000.0) / (1024.0 * 1024.0)
        lastFrames = displayedFrames
        lastBytes = displayedBytes
        lastTickMs = now
        statsView.text = String.format(Locale.US, "fps %.0f · %.1f MB/s · %s", fps, mbPerSec, epochText)
    }

    /** 拆链/销毁：停显隐时序并隐藏。 */
    fun stop() {
        cancelHide()
        overlay.visibility = View.GONE
    }

    private fun show() {
        cancelHide()
        overlay.visibility = View.VISIBLE
        val r = Runnable {
            overlay.visibility = View.GONE
            onHidden?.invoke()
        }
        hideRunnable = r
        handler.postDelayed(r, HIDE_DELAY_MS)
    }

    private fun cancelHide() {
        hideRunnable?.let { handler.removeCallbacks(it) }
        hideRunnable = null
    }

    companion object {
        /** §3.2：chrome 3s 自动隐藏。 */
        private const val HIDE_DELAY_MS = 3000L
    }
}
