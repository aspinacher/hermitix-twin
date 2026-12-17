package com.hermitix.twin.shell

import android.content.Context
import java.io.File

/**
 * 调试钩子：模拟应用目录不可用（②e 降级路径视觉验证；先例 = DebugFakeHost 同口径——
 * 未开启时行为零影响，开启仅限 adb/开发环境）。
 *
 * 用途：降级路径（listApps 失败 → 自动串流桌面 + 驻留 pill「应用目录不可用，已直接串流桌面」）
 * 需旧主机/超时/异常才触发——健康主机 e2e 无法自然复现；开启本钩子使目录查询直接抛异常走降级。
 *
 * 触发（两通道，任一开启即生效；机制与 DebugFakeHost 完全同构）：
 *  ① 标志文件（主通道，SELinux 下 shell 可创建）：
 *     adb shell "mkdir -p /sdcard/Android/data/com.hermitix.twin.shell/files &&
 *       touch /sdcard/Android/data/com.hermitix.twin.shell/files/hermitix-appfail.flag"
 *     （删除文件即关闭）
 *  ② 系统属性（部分环境可 setprop 时可用）：adb shell setprop hermitix.debug.appfail 1
 * 读取带 5s 缓存；边沿日志同 DebugFakeHost（release logcat 不刷屏）。
 */
object DebugAppListFail {
    private const val FLAG_FILE = "hermitix-appfail.flag"
    private const val PROP = "hermitix.debug.appfail"
    private const val CACHE_MS = 5_000L

    @Volatile private var cached: Boolean? = null
    @Volatile private var cachedAtMs = 0L

    /** 钩子是否开启。后台线程调用（目录查询线程内），5s 缓存避免每窗口起进程/反射。 */
    fun enabled(ctx: Context): Boolean {
        val now = System.currentTimeMillis()
        val c = cached
        if (c != null && now - cachedAtMs < CACHE_MS) return c
        val dir = ctx.getExternalFilesDir(null)
        val fx = runCatching { dir != null && File(dir, FLAG_FILE).exists() }.getOrDefault(false)
        val pv = readProp()
        val v = fx || pv == "1"
        // 边沿日志：仅首次求值与状态翻转时打点（e2e 可观测钩子态）。
        if (cached == null || cached != v) {
            android.util.Log.d("HermitixShell", "appfail hook: dir=$dir flagExists=$fx prop='$pv' enabled=$v")
        }
        cached = v
        cachedAtMs = now
        return v
    }

    private fun readProp(): String {
        // (1) 反射 SystemProperties.get（hidden API；被屏蔽时抛异常走回落）
        try {
            val cls = Class.forName("android.os.SystemProperties")
            val m = cls.getMethod("get", String::class.java, String::class.java)
            return (m.invoke(null, PROP, "") as String?) ?: ""
        } catch (_: Throwable) {
            // (2) 回落：getprop 子进程
        }
        try {
            val p = ProcessBuilder("getprop", PROP).redirectErrorStream(true).start()
            val out = p.inputStream.bufferedReader().use { it.readText() }.trim()
            p.waitFor()
            return out
        } catch (_: Throwable) {
            return ""
        }
    }
}
