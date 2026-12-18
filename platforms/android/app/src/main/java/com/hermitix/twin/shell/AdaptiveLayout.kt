package com.hermitix.twin.shell

import android.view.KeyEvent
import androidx.recyclerview.widget.GridLayoutManager
import androidx.recyclerview.widget.RecyclerView

/**
 * v0.17.3 平板/投影仪适配（用户指令 2026-12-18「对于安卓平板、安卓投影仪做下适配」）——
 * 纯 Android API、零新依赖（不引入 androidx.window；屏宽 dp 分桶已满足规格）。
 *
 * A① 主机磁贴网格 span：按屏宽 dp 分桶 <600dp→2 列 / 600-840dp→3 列 / ≥840dp→4 列。
 * 手机竖屏（<600dp）恒 2 列 = v0.17.2 基线不变；平板/投影仪大屏列数增多。
 * manifest configChanges 已声明 orientation|screenSize|screenLayout 等 → 旋转不重建 Activity，
 * MainActivity.onConfigurationChanged 调本对象重算 span（原 DeviceViewToggle 仅 attach 时算一次，
 * 「旋转 span 不重算」遗留风险就此闭合）。
 *
 * ②e 应用网格 span：沿用既有「容器宽 / MIN_APP_TILE_DP」公式（2-6 列，比主机磁贴窄——无地址行），
 * 仅集中到本对象并统一 post 口径（等待真实宽度；宽 0 时回落屏宽，与旧代码首挂回落 2 列同为不可见期占位）。
 *
 * B⑤/B⑥ 遥控器键判定：isDpadKey 供流化页 overlay D-pad 分支（DPAD_CENTER/ENTER = 标准点击语义，
 * 由 focusable+clickable 控件自持；本判定仅负责「overlay 未持焦时把 D-pad 键交给 overlay chrome」）。
 */
object AdaptiveLayout {

    /** ②e：应用磁贴最小列宽（dp）——比主机磁贴窄（无地址行）；360dp 容器 → 3 列。 */
    const val MIN_APP_TILE_DP = 120f

    /** A①：主机磁贴 span 分桶（屏宽 dp）。手机 <600dp → 2 列 = v0.17.2 基线；平板 600-840 → 3；≥840 → 4。 */
    fun hostSpan(screenWidthDp: Int): Int = when {
        screenWidthDp < 600 -> 2
        screenWidthDp < 840 -> 3
        else -> 4
    }

    /** ②e：应用磁贴 span（容器宽 dp / 最小列宽，钳 2-6——旧 setupAppGrid/enterGridMode 同口径）。 */
    fun appSpan(widthDp: Float): Int = (widthDp / MIN_APP_TILE_DP).toInt().coerceIn(2, 6)

    /** A①：主机网格 span 应用（同步——configuration.screenWidthDp 即时可用，无需等布局）。
     *  列表模式（LinearLayoutManager）下安全空转。 */
    fun applyHostGrid(grid: RecyclerView) {
        val lm = grid.layoutManager as? GridLayoutManager ?: return
        lm.spanCount = hostSpan(grid.context.resources.configuration.screenWidthDp)
    }

    /** ②e：应用网格 span 应用（post 等真实宽度——层可见/旋转重排后才有值；宽 0 回落屏宽）。 */
    fun applyAppGrid(grid: RecyclerView) {
        grid.post {
            val lm = grid.layoutManager as? GridLayoutManager ?: return@post
            val widthDp = if (grid.width > 0) grid.width / grid.context.resources.displayMetrics.density
            else grid.context.resources.configuration.screenWidthDp.toFloat()
            lm.spanCount = appSpan(widthDp)
        }
    }

    /** B⑥：D-pad 键族（方向 + 中心 + Enter）——遥控器 chrome 交互判定用。 */
    fun isDpadKey(keyCode: Int): Boolean = when (keyCode) {
        KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_DOWN,
        KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_DPAD_RIGHT,
        KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_ENTER -> true
        else -> false
    }
}
