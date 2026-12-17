package com.hermitix.twin.shell

import android.view.KeyEvent

/**
 * Android KeyEvent → 主机侧键名映射（独立实现；语义对齐 macOS 壳 InputBridge.protocolKeyName）。
 *
 * 键名表 = 主机 key_from_name 接受集（crates/hermitix-input/src/lib.rs:389-472，US ANSI 口径）：
 * a-z、0-9、space、enter、esc、tab、backspace、shift/ctrl/alt/win、up/down/left/right、
 * f1-f12、home/end/pageup/pagedown/insert/delete、kp_0-kp_9。
 * 表外键返回 null（壳侧跳过 = 不发 = 不吃 Nack）。
 */
object Keys {
    /** 修饰位掩码（model.rs:53-56）：0x01 CTRL / 0x02 ALT / 0x04 SHIFT / 0x08 WIN。 */
    const val MOD_CTRL: UByte = 0x01u
    const val MOD_ALT: UByte = 0x02u
    const val MOD_SHIFT: UByte = 0x04u
    const val MOD_WIN: UByte = 0x08u

    fun isModifier(keyCode: Int): Boolean = when (keyCode) {
        KeyEvent.KEYCODE_SHIFT_LEFT, KeyEvent.KEYCODE_SHIFT_RIGHT,
        KeyEvent.KEYCODE_CTRL_LEFT, KeyEvent.KEYCODE_CTRL_RIGHT,
        KeyEvent.KEYCODE_ALT_LEFT, KeyEvent.KEYCODE_ALT_RIGHT,
        KeyEvent.KEYCODE_META_LEFT, KeyEvent.KEYCODE_META_RIGHT -> true
        else -> false
    }

    fun modifierBit(keyCode: Int): UByte = when (keyCode) {
        KeyEvent.KEYCODE_SHIFT_LEFT, KeyEvent.KEYCODE_SHIFT_RIGHT -> MOD_SHIFT
        KeyEvent.KEYCODE_CTRL_LEFT, KeyEvent.KEYCODE_CTRL_RIGHT -> MOD_CTRL
        KeyEvent.KEYCODE_ALT_LEFT, KeyEvent.KEYCODE_ALT_RIGHT -> MOD_ALT
        KeyEvent.KEYCODE_META_LEFT, KeyEvent.KEYCODE_META_RIGHT -> MOD_WIN
        else -> 0u
    }

    /** 事件携带的当前修饰掩码（不含事件自身按键）。 */
    fun modsFromMeta(event: KeyEvent): UByte {
        var m: UByte = 0u
        val ms = event.metaState
        if (ms and KeyEvent.META_CTRL_MASK != 0) m = m or MOD_CTRL
        if (ms and KeyEvent.META_ALT_MASK != 0) m = m or MOD_ALT
        if (ms and KeyEvent.META_SHIFT_MASK != 0) m = m or MOD_SHIFT
        if (ms and KeyEvent.META_META_MASK != 0) m = m or MOD_WIN
        return m
    }

    /** 主机表内键名；表外键 null（跳过）。 */
    fun keyName(event: KeyEvent): String? {
        val keyCode = event.keyCode
        when {
            keyCode in KeyEvent.KEYCODE_F1..KeyEvent.KEYCODE_F12 ->
                return "f" + (keyCode - KeyEvent.KEYCODE_F1 + 1)
            keyCode in KeyEvent.KEYCODE_NUMPAD_0..KeyEvent.KEYCODE_NUMPAD_9 ->
                return "kp_" + (keyCode - KeyEvent.KEYCODE_NUMPAD_0)
        }
        return when (keyCode) {
            KeyEvent.KEYCODE_ESCAPE -> "esc"
            KeyEvent.KEYCODE_TAB -> "tab"
            KeyEvent.KEYCODE_DEL -> "backspace"
            KeyEvent.KEYCODE_FORWARD_DEL -> "delete"
            KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER, KeyEvent.KEYCODE_DPAD_CENTER -> "enter"
            KeyEvent.KEYCODE_SPACE -> "space"
            KeyEvent.KEYCODE_DPAD_UP -> "up"
            KeyEvent.KEYCODE_DPAD_DOWN -> "down"
            KeyEvent.KEYCODE_DPAD_LEFT -> "left"
            KeyEvent.KEYCODE_DPAD_RIGHT -> "right"
            KeyEvent.KEYCODE_HOME -> "home"
            // SDK 34 无 KEYCODE_END——End 键 = KEYCODE_MOVE_END（javap 核实）。
            KeyEvent.KEYCODE_MOVE_END -> "end"
            // 主机表含 printscreen；Android 侧 KEYCODE_SYSRQ（API 24+）可映射。
            KeyEvent.KEYCODE_SYSRQ -> "printscreen"
            KeyEvent.KEYCODE_PAGE_UP -> "pageup"
            KeyEvent.KEYCODE_PAGE_DOWN -> "pagedown"
            KeyEvent.KEYCODE_INSERT -> "insert"
            else -> {
                // 可打印字符：unicodeChar → a-z/0-9（主机表收录集）；符号键主机表未收录——跳过。
                val ch = event.unicodeChar
                if (ch != 0) {
                    val lower = ch.toChar().lowercaseChar()
                    if (lower in 'a'..'z' || lower in '0'..'9') return lower.toString()
                }
                null
            }
        }
    }
}
