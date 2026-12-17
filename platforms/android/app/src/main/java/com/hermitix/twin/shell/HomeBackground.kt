package com.hermitix.twin.shell

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.provider.OpenableColumns
import android.util.Log
import android.view.View
import android.widget.ImageView
import androidx.fragment.app.FragmentActivity
import java.io.File

/**
 * P10 §3.6 首页背景图片（用户要求 2026-12-17「需要支持自定义背景图片」，spec v3.1；
 * 与 twin 端 d73f592 background.rs 同语义）。分工：
 * - **存储**（HomeBackgroundStore）：选中后**复制**入 filesDir 根 `home-background.<原扩展名>`
 *   （原路径失效不影响；占用≈单图）；持久化 = **以文件存在为准**（无配置字段；清除 =
 *   删文件）。同干多文件按名排序取首条（与 twin image_path_in 一致）。
 * - **渲染**（HomeBackground）：activity_main.xml 根级 ImageView（centerCrop 等比填满居中裁切）
 *   + scrim 覆层（可读性保护；@color/home_scrim 走 values/values-night 主题资源机制：
 *   浅板白 45% / 深板黑 45%，随 ThemeChoice 物化自动换值——渲染代码零主题分支）。
 *   层可见性 = 文件在位；背景只在设备列表页露出——appGridLayer/streamLayer 为不透明层
 *   盖住（spec §3.6 范围口径：首页/浏览页背景、流化页无；同 twin：背景仅挂设备列表面板）。
 * - **零回归**：无图 = 层 GONE = 现状 palette 背景直出。
 *
 * 接线：MainActivity.onCreate 一行 apply（启动重放）；设置行选择/清除（SettingsDialogFragment）
 * 复制/删文件后复用同一 apply。设置入口 gear 仅流化中存在——流化期设置后首页层已物化
 * （layer 可见性不依赖 homeContent 可见），断开回首页即生效。
 */
object HomeBackgroundStore {
    /** 背景图片文件名干（固定；扩展名随原文件，spec §3.6 `home-background.*`）。 */
    const val FILE_STEM = "home-background"

    /** 安装中间临时文件（不匹配 home-background.* 前缀 → 不参与在位判定；失败即删）。 */
    private const val TMP_NAME = ".bg-install-tmp"

    /** 当前生效背景图片（filesDir 根 home-background.*；多条按名排序取首条——同 twin）。 */
    fun imageFile(dir: File): File? =
        dir.listFiles { f -> f.isFile && f.name.startsWith("$FILE_STEM.") }
            ?.sortedBy { it.name }
            ?.firstOrNull()

    /**
     * 选中 → 复制入 `home-background.<扩展名>`（spec §3.6 存储口径；同 twin install：
     * 先清旧、只允许一张背景图；复制非移动——源路径失效不影响）。扩展名 = 原文件名
     * 扩展名（DISPLAY_NAME），缺失回落 MIME 子类型；皆无 → 抛错（UI 层报状态行）。
     * 先写临时文件再 rename（防半截文件参与在位判定）；失败删临时并原样抛出。
     */
    fun install(ctx: Context, uri: Uri): File {
        val dir = ctx.filesDir
        val ext = extensionOf(ctx, uri)
        val tmp = File(dir, TMP_NAME)
        tmp.delete()
        try {
            ctx.contentResolver.openInputStream(uri)?.use { input ->
                tmp.outputStream().use { output -> input.copyTo(output) }
            } ?: throw IllegalStateException("无法打开图片流")
            imageFile(dir)?.delete() // 只允许一张背景图（同 twin install_in）
            val target = File(dir, "$FILE_STEM.$ext")
            if (!tmp.renameTo(target)) throw IllegalStateException("背景文件写入失败")
            return target
        } catch (e: Throwable) {
            tmp.delete()
            throw e
        }
    }

    /** 清除 = 删除背景图片文件（spec §3.6：持久化以文件存在为准，无配置可写）。
     *  返回是否删掉了文件（无图 = false，UI 层按「未设置」提示，不当错误——同 twin clear）。 */
    fun clear(ctx: Context): Boolean = imageFile(ctx.filesDir)?.delete() == true

    /** 扩展名：原文件名扩展名优先（同 twin「原扩展名」口径），MIME 子类型回落（image/jpeg→jpeg）。 */
    private fun extensionOf(ctx: Context, uri: Uri): String {
        var name: String? = null
        ctx.contentResolver.query(uri, null, null, null, null)?.use { c ->
            val idx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
            if (idx >= 0 && c.moveToFirst()) name = c.getString(idx)
        }
        val fromName = name?.substringAfterLast('.', "")?.lowercase()
        if (!fromName.isNullOrBlank()) return fromName
        val mime = ctx.contentResolver.getType(uri)?.substringAfterLast('/', "")
        if (!mime.isNullOrBlank()) return mime
        throw IllegalStateException("无法判定图片格式（请选择 png/jpg/bmp/webp 图片）")
    }
}

/**
 * 首页背景物化（唯一渲染入口；MainActivity.onCreate 启动重放 + 设置行选择/清除共用）。
 * 无图 = 层 GONE（零回归）；有图 = 后台线程解码（inSampleSize 按屏幕尺寸降采样，防大图
 * 全分辨率主线程解码卡顿）后回主线程上屏。主题联动无运行时分支：scrim 色值在资源层
 * （values 白 45% / values-night 黑 45%），ThemeChoice 换板（attachBaseContext uiMode 覆写
 * + recreate）自动命中。
 */
object HomeBackground {

    fun apply(activity: FragmentActivity) {
        val img = activity.findViewById<ImageView>(R.id.homeBackground) ?: return
        val scrim = activity.findViewById<View>(R.id.homeScrim) ?: return
        val file = HomeBackgroundStore.imageFile(activity.filesDir)
        if (file == null) {
            img.setImageDrawable(null)
            img.visibility = View.GONE
            scrim.visibility = View.GONE
            return
        }
        Thread {
            val bmp = decodeScaled(activity, file)
            img.post {
                if (activity.isFinishing || activity.isDestroyed) return@post
                if (bmp == null) {
                    Log.w(TAG, "background decode failed: ${file.name}")
                    img.visibility = View.GONE
                    scrim.visibility = View.GONE
                    return@post
                }
                img.setImageBitmap(bmp)
                img.visibility = View.VISIBLE
                scrim.visibility = View.VISIBLE
            }
        }.start()
    }

    /** 2 的幂降采样解码（目标 ≥ 屏幕尺寸；标准 inSampleSize 口径）。 */
    private fun decodeScaled(ctx: Context, f: File): Bitmap? {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(f.absolutePath, bounds)
        if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
        val targetW = ctx.resources.displayMetrics.widthPixels.coerceAtLeast(1)
        val targetH = ctx.resources.displayMetrics.heightPixels.coerceAtLeast(1)
        var sample = 1
        while (bounds.outWidth / (sample * 2) >= targetW &&
            bounds.outHeight / (sample * 2) >= targetH) {
            sample *= 2
        }
        return BitmapFactory.decodeFile(
            f.absolutePath, BitmapFactory.Options().apply { inSampleSize = sample })
    }

    private const val TAG = "HermitixShell"
}
