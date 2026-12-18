package com.hermitix.twin.shell

import android.view.LayoutInflater
import android.view.View
import android.view.ViewGroup
import android.widget.TextView
import androidx.recyclerview.widget.RecyclerView
import uniffi.hermitix.AppEntry

/**
 * P10 ②e AppTile 网格适配器（spec v2 §3.0 两级导航二级 / §3.1 AppTile v1 形态）：
 * 首字母占位砖（accent-dim 紫底 + 大首字）+ 名称下方；列数自适应 2-6，span 数由
 * MainActivity 按容器宽度计算后设置（与 HostAdapter 同法，item_host_tile 模式沿用）。
 *
 * 「桌面」磁贴恒置首位（position 0）：id = hermitix_core::CAPTURE_TARGET_DESKTOP 保留语义
 * （"desktop"，model.rs:302；主机侧幂等切换回桌面采集，hostcmd.rs:87-90）；名称「桌面」、首字「桌」。
 *
 * v1 backlog（不做，只记录）：封面图（artwork 传输协议缺）/ 运行中 success 徽标（AppEntry 无 running 字段）。
 */
class AppGridAdapter(
    private val onTileClick: (AppEntry) -> Unit,
) : RecyclerView.Adapter<AppGridAdapter.AppHolder>() {

    private var items: List<AppEntry> = emptyList()

    /** 桌面磁贴：不依赖目录数据（目录查询成功/为空都恒显；查询失败走降级不进网格页）。 */
    val desktopEntry: AppEntry = AppEntry(
        id = DESKTOP_APP_ID,
        name = DESKTOP_APP_NAME,
        exePath = "",
        windowTitleHint = null,
        artworkPath = null,
    )

    /** 目录加载后整表刷新（列表规模小，v1 从简；与 HostAdapter 同法）。 */
    fun submit(apps: List<AppEntry>) {
        items = listOf(desktopEntry) + apps
        notifyDataSetChanged()
    }

    class AppHolder(
        val root: View,
        val letter: TextView,
        val name: TextView,
    ) : RecyclerView.ViewHolder(root)

    override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): AppHolder {
        val v = LayoutInflater.from(parent.context).inflate(R.layout.item_app_tile, parent, false)
        return AppHolder(v, v.findViewById(R.id.appTileLetter), v.findViewById(R.id.appTileName))
    }

    override fun onBindViewHolder(holder: AppHolder, position: Int) {
        val e = items[position]
        holder.name.text = e.name
        holder.letter.text = initialOf(e.name)
        // v0.17.3 遥控/平板适配 B①：非触摸设备可聚焦（D-pad 二维导航；焦点环 = bg_focus_ring foreground 层）；
        // 触摸手机保持不可聚焦（零回归）。
        holder.root.isFocusable = !holder.root.isInTouchMode
        holder.root.setOnClickListener { onTileClick(e) }
    }

    override fun getItemCount(): Int = items.size

    companion object {
        /** 保留 id，与 hermitix_core::CAPTURE_TARGET_DESKTOP 同源（勿改字面量）。 */
        const val DESKTOP_APP_ID = "desktop"
        const val DESKTOP_APP_NAME = "桌面"

        /** 首字 = 名称首个非空白字符（字母大写化；中文原样）；空名兜底 "?"。 */
        fun initialOf(name: String): String {
            val c = name.trim().firstOrNull() ?: return "?"
            return c.uppercaseChar().toString()
        }
    }
}
