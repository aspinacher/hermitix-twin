package com.hermitix.twin.shell

import android.os.Handler
import android.widget.TextView

/**
 * P10 §3.5 StatusPill（**纯呈现层**）：底部居中深色 pill（elevated 底 + text，布局在 activity_main）。
 *
 * 本类只管 显示/隐藏/自隐 与同文案去重；fc10077 的 statusHoldUntilMs 6s 保持窗与
 * pollSetStatus 让路语义原样留在 MainActivity——pill 是呈现、hold 是时序（任务书口径）。
 *
 * 去重（D8）：轮询每 3s 写同一文案时不重显/不续命——避免 pill 频闪或常驻；
 * 文案变化才重显并重置自隐窗。错误类消息 autoHideMs=0 驻留（§3.5「错误可驻留到下次操作」，
 * 直到被下一条状态替换或用户动作 clear）。
 */
class StatusPill(
    private val pill: TextView,
    private val handler: Handler,
)
{
    private var hideRunnable: Runnable? = null
    private var lastText: String? = null

    /** 显示；autoHideMs <= 0 = 驻留（错误/会话终断类）。同文案且已显示/已隐藏均不重显。 */
    fun show(text: String, autoHideMs: Long) {
        if (text == lastText) return
        lastText = text
        cancelHide()
        pill.text = text
        pill.visibility = android.view.View.VISIBLE
        if (autoHideMs > 0L) {
            val r = Runnable { pill.visibility = android.view.View.GONE }
            hideRunnable = r
            handler.postDelayed(r, autoHideMs)
        }
    }

    /** 清除（用户动作：「错误可驻留到下次操作」——点磁贴/刷新/连接/断开等清除驻留错误）。 */
    fun clear() {
        lastText = null
        cancelHide()
        pill.visibility = android.view.View.GONE
    }

    private fun cancelHide() {
        hideRunnable?.let { handler.removeCallbacks(it) }
        hideRunnable = null
    }
}
