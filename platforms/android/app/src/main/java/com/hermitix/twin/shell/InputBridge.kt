package com.hermitix.twin.shell

import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import uniffi.hermitix.HermitixFfiException
import uniffi.hermitix.InputDto
import uniffi.hermitix.InputKind
import uniffi.hermitix.InputPhaseDto
import uniffi.hermitix.Session
import kotlin.math.abs
import kotlin.math.roundToInt

/**
 * 输入采集 → InputDto → session.sendInput（语义对齐 macOS 壳 InputBridge.swift；Android 独立实现）。
 *
 * v1 边界：仅视频区聚焦时采集（Android 焦点模型，对应 macOS「本地事件监控」）；
 * sendInput 为同步 FFI（DTO 序列化 + UDP 发送，微秒级），逐事件直发不排队。
 *
 * 键名表 = 主机 key_from_name 接受集（见 Keys.kt）；表外键不发（发了只会吃 Nack）。
 * mods 位掩码（model.rs:53-56）：0x01 CTRL / 0x02 ALT / 0x04 SHIFT / 0x08 WIN。
 * 坐标系：Android 视图坐标原点即左上，与主机屏幕约定一致 → nx/ny 直接归一化、
 * 无需翻转（macOS 壳因 AppKit 左下原点须 1-y 翻转——此差异为平台坐标系统一所致）。
 * 按键相位：key（无修饰，协议 v1）/ chord（带修饰或裸修饰，协议 v2 门由 transport 判定）。
 */
class InputBridge(
    private val videoView: () -> View?,
    private val onSendFailure: (HermitixFfiException) -> Unit,
) {
    private var session: Session? = null
    private var enabled = false

    /** 滚轮像素累积 → 「格」换算累积器（v1 近似，见 handleGenericMotion 注）。 */
    private var scrollAccumX = 0f
    private var scrollAccumY = 0f

    /** 会话变化时由控制器调用（connect 成功传会话 / 断开与销毁传 null）。 */
    fun updateSession(s: Session?) {
        session = s
        scrollAccumX = 0f
        scrollAccumY = 0f
    }

    fun setEnabled(on: Boolean) {
        enabled = on
        scrollAccumX = 0f
        scrollAccumY = 0f
    }

    // MARK: - 键盘

    fun handleKeyDown(event: KeyEvent): Boolean = handleKey(event, true)
    fun handleKeyUp(event: KeyEvent): Boolean = handleKey(event, false)

    private fun handleKey(event: KeyEvent, down: Boolean): Boolean {
        if (!enabled) return false
        val s = session ?: return false
        // 按键重复（长按）不发：主机侧 Down 已持有，重复 Down 无意义且刷 seq（同 macOS isARepeat）。
        if (down && event.repeatCount > 0) return true
        if (Keys.isModifier(event.keyCode)) {
            // 裸修饰持/放：chord + key=null（model.rs:151 语义；对应 macOS flagsChanged）。
            val bit = Keys.modifierBit(event.keyCode)
            send(s, InputDto(
                kind = InputKind.CHORD, nx = 0f, ny = 0f, button = 0u, down = down,
                dx = 0, dy = 0, key = null, mods = bit,
                phase = if (down) InputPhaseDto.DOWN else InputPhaseDto.UP,
                touchId = 0u, touchPhase = null, pressure = 0f))
            return true
        }
        val keyName = Keys.keyName(event) ?: return true // 表外键不发（不吃 Nack）。
        val mods = Keys.modsFromMeta(event)
        if (mods == 0u.toUByte()) {
            // 无修饰：InputKind.key（协议 v1 即可，不经 v2 门）。
            send(s, InputDto(
                kind = InputKind.KEY, nx = 0f, ny = 0f, button = 0u, down = down,
                dx = 0, dy = 0, key = keyName, mods = 0u, phase = null,
                touchId = 0u, touchPhase = null, pressure = 0f))
        } else {
            // 带修饰：InputKind.chord（协议 v2 门由 transport 判定，旧对端回 Protocol 码，
            // 控制器经 onSendFailure 给提示）。
            send(s, InputDto(
                kind = InputKind.CHORD, nx = 0f, ny = 0f, button = 0u, down = down,
                dx = 0, dy = 0, key = keyName, mods = mods,
                phase = if (down) InputPhaseDto.DOWN else InputPhaseDto.UP,
                touchId = 0u, touchPhase = null, pressure = 0f))
        }
        return true
    }

    // MARK: - 触摸（单指 = 左键拖拽语义，v1）

    fun handleTouch(event: MotionEvent, view: View): Boolean {
        if (!enabled) return false
        val s = session ?: return false
        val w = view.width
        val h = view.height
        if (w <= 0 || h <= 0) return false
        var nx = event.x / w
        var ny = event.y / h
        nx = nx.coerceIn(0f, 1f)
        ny = ny.coerceIn(0f, 1f)
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                sendMouse(s, nx, ny)
                sendMouseButton(s, 0u, true)
            }
            MotionEvent.ACTION_MOVE -> sendMouse(s, nx, ny)
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                sendMouse(s, nx, ny)
                sendMouseButton(s, 0u, false)
            }
            MotionEvent.ACTION_HOVER_MOVE -> sendMouse(s, nx, ny)
        }
        return true
    }

    // MARK: - 滚轮/触控板（onGenericMotionEvent）

    fun handleGenericMotion(event: MotionEvent, view: View): Boolean {
        if (!enabled) return false
        val s = session ?: return false
        // AXIS_SCROLL：Android 为连续像素值（含惯性动量）——累积到阈值才发一格
        //（v1 近似：60px ≈ 1 格；对应 macOS scrollingDelta 四舍五入口径，假设记入回报）。
        // SDK 34 桩已移除 getScrollX/Y（javap 核实）——用轴值 API：AXIS_HSCROLL=10 / AXIS_VSCROLL=9。
        // 符号约定（正=向下/向右滚）为 v1 假设，实机方向反了则在此取反（记入回报）。
        scrollAccumX += event.getAxisValue(MotionEvent.AXIS_HSCROLL)
        scrollAccumY += event.getAxisValue(MotionEvent.AXIS_VSCROLL)
        var sent = false
        if (abs(scrollAccumX) >= SCROLL_PIXELS_PER_NOTCH) {
            val notches = (scrollAccumX / SCROLL_PIXELS_PER_NOTCH).roundToInt()
            scrollAccumX -= notches * SCROLL_PIXELS_PER_NOTCH
            send(s, scrollDto(notches, 0))
            sent = true
        }
        if (abs(scrollAccumY) >= SCROLL_PIXELS_PER_NOTCH) {
            val notches = (scrollAccumY / SCROLL_PIXELS_PER_NOTCH).roundToInt()
            scrollAccumY -= notches * SCROLL_PIXELS_PER_NOTCH
            send(s, scrollDto(0, notches))
            sent = true
        }
        return sent
    }

    private fun scrollDto(dx: Int, dy: Int): InputDto = InputDto(
        kind = InputKind.SCROLL, nx = 0f, ny = 0f, button = 0u, down = false,
        dx = dx, dy = dy, key = null, mods = 0u, phase = null,
        touchId = 0u, touchPhase = null, pressure = 0f)

    // MARK: - 鼠标

    private fun sendMouse(s: Session, nx: Float, ny: Float) {
        send(s, InputDto(
            kind = InputKind.MOUSE_MOVE, nx = nx, ny = ny, button = 0u, down = false,
            dx = 0, dy = 0, key = null, mods = 0u, phase = null,
            touchId = 0u, touchPhase = null, pressure = 0f))
    }

    private fun sendMouseButton(s: Session, button: UByte, down: Boolean) {
        // button 口径：协议 0=左 1=右 2=中（model.rs:142）；v1 只映射左键（触摸拖拽）。
        send(s, InputDto(
            kind = InputKind.MOUSE_BUTTON, nx = 0f, ny = 0f, button = button, down = down,
            dx = 0, dy = 0, key = null, mods = 0u, phase = null,
            touchId = 0u, touchPhase = null, pressure = 0f))
    }

    // MARK: - 发送

    private fun send(s: Session, dto: InputDto) {
        try {
            s.sendInput(dto)
        } catch (e: HermitixFfiException) {
            onSendFailure(e)
        } catch (_: Exception) {
            // 非 FFI 错误（理论上不出现）：忽略，不打断用户（同 macOS 壳语义）。
        }
    }

    companion object {
        /** v1 滚轮格换算阈值（px/格）；实机手感偏差时调整（假设记入回报）。 */
        private const val SCROLL_PIXELS_PER_NOTCH = 60f
    }
}
