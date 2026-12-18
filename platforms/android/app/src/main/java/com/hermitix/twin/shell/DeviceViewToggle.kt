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
 * 平铺 = GridLayoutManager（列数自适应，span 规则集中 AdaptiveLayout：屏宽 dp 分桶
 * <600→2 / 600-840→3 / ≥840→4；手机基线 2 列不变，旋转由 MainActivity.onConfigurationChanged 重算）；
 * 列表 = LinearLayoutManager 行式（item_host_row，HostAdapter.tileMode 定视图类型）。
 * 切换 = LayoutManager 换装 + 整表刷新 + 即时落盘；启动 = 读持久值重放同一 apply。
 */
object DeviceViewToggle {

    fun attach(activity: FragmentActivity, recycler: RecyclerView, adapter: HostAdapter) {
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
                // 列数自适应：span 规则集中 AdaptiveLayout.applyHostGrid（屏宽分桶、同步计算；手机 <600dp → 2 列不变）。
                AdaptiveLayout.applyHostGrid(recycler)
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
