package com.hermitix.twin.shell

import android.content.Context
import uniffi.hermitix.DeviceEntry
import java.io.File

/**
 * 调试钩子：假主机注入（先例 = Rust 侧 HT_DUMP_PIN 调试开关；本钩子与其同口径——
 * 未开启时行为零影响，开启仅限 adb/开发环境）。
 *
 * 用途：模拟器 slirp 不过 mDNS 组播 → listHosts 恒空 → HostTile 磁贴网格无数据可渲染
 * （视觉缺口）。开启后在 listHosts 结果追加一条仿真 DeviceEntry，仅供磁贴视觉验证。
 *
 * 触发（两通道，任一开启即生效）：
 *  ① 标志文件（模拟器实测可用；SELinux 下 shell 不能 setprop 未知前缀，故为主通道；
 *     包目录由应用首启自动创建，亦可 mkdir -p 先行）：
 *     adb shell "mkdir -p /sdcard/Android/data/com.hermitix.twin.shell/files &&
 *       touch /sdcard/Android/data/com.hermitix.twin.shell/files/hermitix-fakehost.flag"
 *     （删除文件即关闭；应用可读自身包目录下 shell 创建的文件，FUSE 按属主放行，无需 chmod）
 *  ② 系统属性（部分环境可 setprop 时可用）：adb shell setprop hermitix.debug.fakehost 1
 * 读取带 5s 缓存（3s 轮询/手动「立即刷新」均可命中）；触发后约 5s 内生效，无需重启。
 *
 * 属性读取途径：反射 android.os.SystemProperties（多数版本 greylist 容忍）；
 * 被拒时回落 getprop 子进程（/system/bin/getprop 对应用可执行）。
 */
object DebugFakeHost {
    private const val FLAG_FILE = "hermitix-fakehost.flag"
    private const val PROP = "hermitix.debug.fakehost"
    private const val CACHE_MS = 5_000L

    @Volatile private var cached: Boolean? = null
    @Volatile private var cachedAtMs = 0L

    /** 钩子是否开启。后台线程调用（轮询线程内），5s 缓存避免每窗口起进程/反射。 */
    fun enabled(ctx: Context): Boolean {
        val now = System.currentTimeMillis()
        val c = cached
        if (c != null && now - cachedAtMs < CACHE_MS) return c
        val dir = ctx.getExternalFilesDir(null)
        val fx = runCatching { dir != null && File(dir, FLAG_FILE).exists() }.getOrDefault(false)
        val pv = readProp()
        val v = fx || pv == "1"
        // 边沿日志：仅首次求值与状态翻转时打点（release logcat 不刷屏；e2e 可观测钩子态）
        if (cached == null || cached != v) {
            android.util.Log.d("HermitixShell", "fakehost hook: dir=$dir flagExists=$fx prop='$pv' enabled=$v")
        }
        cached = v
        cachedAtMs = now
        return v
    }

    /** 假主机：字段以生成绑定 DeviceEntry(id, name, addr, paired) 为准；在列表即在线（发现语义）。 */
    fun fakeEntry(): DeviceEntry = DeviceEntry(
        id = "fake-host-001",
        name = "测试主机（假）",
        addr = "10.0.2.2:48010",
        paired = false,
    )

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
