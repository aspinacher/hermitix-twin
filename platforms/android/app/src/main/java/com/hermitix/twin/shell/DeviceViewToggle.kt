package com.hermitix.twin.shell

import android.content.Context
import android.widget.TextView
import androidx.fragment.app.FragmentActivity
import androidx.recyclerview.widget.GridLayoutManager
import androidx.recyclerview.widget.LinearLayoutManager
import androidx.recyclerview.widget.RecyclerView

/**
 * P10 §3.1 v2.1 视图切换持久化（用户要求 2026-12-17）：设备列表 平铺 ⇄ 列表，默认 = 平铺。
 * 与 ThemeStore/「显示统计」开关同款 SharedPreferences 机制（twin_shell 文件 =
 * MainActivity.PREFS_NAME）；键与 twin core config 字段 device_list_tile 同名同义
 * （bool，缺省 true = 平铺，旧数据缺键 = 默认平铺）。读 = 启动 attach；写 = 分段点击
 * 即落盘（纯呈现层切换，无 recreate、FFI/会话语义零涉及）。
 */
object DeviceListStore {
    private const val KEY_TILE = "device_list_tile"

    fun isTile(ctx: Context): Boolean =
        ctx.getSharedPreferences(MainActivity.PREFS_NAME, Context.MODE_PRIVATE)
            .getBoolean(KEY_TILE, true)

    fun setTile(ctx: Context, tile: Boolean) {
        ctx.getSharedPreferences(MainActivity.PREFS_NAME, Context.MODE_PRIVATE)
            .edit().putBoolean(KEY_TILE, tile).apply()
    }
}

/**
 * 页头两态分段 + 布局切换控制器（§3.1 v2.1；MainActivity 仅 setupGrid 一行 attach 接线）。
 * 分段形态循 §3.4 F5 胶囊（设置主题行同口径）：选中 = accent 底 + on_accent 白字、
 * 未选中 = elevated 底 + text2 灰字；字形与 twin 对齐（▦ 平铺 / ☰ 列表，语言无关，
 * connect_panel.rs VIEW_TILE_GLYPH/VIEW_LIST_GLYPH 同源）。
 *
 * 平铺 = GridLayoutManager（列数自适应 2-6，公式与原 setupGrid 同口径：容器宽/minTileDp）；
 * 列表 = LinearLayoutManager 行式（item_host_row，HostAdapter.tileMode 定视图类型）。
 * 切换 = LayoutManager 换装 + 整表刷新 + 即时落盘；启动 = 读持久值重放同一 apply。
 */
object DeviceViewToggle {

    fun attach(activity: FragmentActivity, recycler: RecyclerView, adapter: HostAdapter, minTileDp: Float) {
        val tileSeg = activity.findViewById<TextView>(R.id.segViewTile)
        val listSeg = activity.findViewById<TextView>(R.id.segViewList)

        fun paint(tile: Boolean) {
            tileSeg.setBackgroundResource(
                if (tile) R.drawable.bg_segment_selected else R.drawable.bg_segment_unselected)
            tileSeg.setTextColor(tileSeg.context.getColor(if (tile) R.color.on_accent else R.color.text2))
            listSeg.setBackgroundResource(
                if (tile) R.drawable.bg_segment_unselected else R.drawable.bg_segment_selected)
            listSeg.setTextColor(listSeg.context.getColor(if (tile) R.color.text2 else R.color.on_accent))
        }

        fun apply(tile: Boolean) {
            adapter.tileMode = tile
            recycler.layoutManager =
                if (tile) GridLayoutManager(activity, 2) else LinearLayoutManager(activity)
            if (tile) {
                // 列数自适应重算（原 setupGrid 同口径）：post 等待真实宽度（首挂宽 0 → 回落 2）。
                recycler.post {
                    val widthDp = recycler.width / activity.resources.displayMetrics.density
                    val span = (widthDp / minTileDp).toInt().coerceIn(2, 6)
                    (recycler.layoutManager as? GridLayoutManager)?.spanCount = span
                }
            }
            adapter.notifyDataSetChanged()
            paint(tile)
        }

        tileSeg.setOnClickListener {
            if (!adapter.tileMode) {
                DeviceListStore.setTile(activity, true)
                apply(true)
            }
        }
        listSeg.setOnClickListener {
            if (adapter.tileMode) {
                DeviceListStore.setTile(activity, false)
                apply(false)
            }
        }

        apply(DeviceListStore.isTile(activity))
    }
}