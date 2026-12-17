package com.hermitix.twin.shell

import android.content.Context

/**
 * P10 §1.2 v3：主题三态（2026-12-17 用户裁决「默认更舒服的颜色，设置里支持切换」→ 默认浅色）。
 * - LIGHT 浅色（默认）：values/ 浅板（§1.1）；
 * - DARK 深色：values-night/ 暗板（§1 v2 表值原样）；
 * - AUTO 跟随系统：不覆写 uiMode，values-night 按系统深色模式自动命中。
 * id = 持久值（字符串）；未知/缺失回落 LIGHT（默认浅色板裁决）。
 */
enum class ThemeChoice(val id: String) {
    LIGHT("light"),
    DARK("dark"),
    AUTO("auto");

    companion object {
        fun fromId(id: String?): ThemeChoice = values().firstOrNull { it.id == id } ?: LIGHT
    }
}

/**
 * 主题持久化：与「显示统计」同款 SharedPreferences 机制（twin_shell 文件 =
 * MainActivity.PREFS_NAME，internal 同源）。读发生在 MainActivity.attachBaseContext
 * （资源层、先于 onCreate）→ uiMode 覆写生效；写 = 设置行切换 + recreate（§1.2 即时物化）。
 */
object ThemeStore {
    private const val KEY_THEME = "theme_choice"

    fun get(ctx: Context): ThemeChoice = ThemeChoice.fromId(
        ctx.getSharedPreferences(MainActivity.PREFS_NAME, Context.MODE_PRIVATE)
            .getString(KEY_THEME, null)
    )

    fun set(ctx: Context, choice: ThemeChoice) {
        ctx.getSharedPreferences(MainActivity.PREFS_NAME, Context.MODE_PRIVATE)
            .edit().putString(KEY_THEME, choice.id).apply()
    }
}
