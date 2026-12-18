package com.hermitix.twin.shell

import android.view.LayoutInflater
import android.view.View
import android.view.ViewGroup
import android.widget.TextView
import androidx.recyclerview.widget.RecyclerView
import uniffi.hermitix.DeviceEntry

/**
 * P10 §3.1 HostTile 磁贴网格适配器（RecyclerView + GridLayoutManager；列数自适应 2-6，
 * span 数由 DeviceViewToggle 按容器宽度计算后设置）。
 *
 * 磁贴视觉/选中描边 = bg_host_tile selector（surface r14；selected/pressed = elevated + 2dp accent
 * 描边，D2：规范 2px 在 440dpi 近不可见，按 2dp 实现）。状态点（D7）：发现即在线 = success；
 * 已连接（DeviceEntry.addr == peerAddr）= accent；text2/离线 drawable 留档（v1 发现语义不可达）。
 *
 * §3.1 v2.1 视图切换（用户要求 2026-12-17）：单数据源双视图——tileMode=true 平铺
 * （item_host_tile）/ false 列表行（item_host_row：状态点+名称+地址小字+入口，行结构对齐
 * twin host_row）；视图类型由 getItemViewType 判定，LayoutManager 换装与分段 UI 在
 * DeviceViewToggle（MainActivity 最小接线）。submit() 签名不变——reloadGrid/
 * deviceTileClicked/teardownSession 调用点零回归。
 */
class HostAdapter(
    private val onTileClick: (DeviceEntry) -> Unit,
) : RecyclerView.Adapter<RecyclerView.ViewHolder>() {

    /** §3.1 v2.1：true = 平铺（默认）；false = 列表行。绑定按位置定视图类型。 */
    var tileMode: Boolean = true

    private var items: List<DeviceEntry> = emptyList()
    private var selectedId: String? = null
    private var connectedAddr: String? = null

    /** 轮询/选中变化后整表刷新（列表规模小，v1 从简；滚动位置由 RecyclerView 保持）。 */
    fun submit(list: List<DeviceEntry>, selected: String?, connected: String?) {
        items = list
        selectedId = selected
        connectedAddr = connected
        notifyDataSetChanged()
    }

    class TileHolder(
        val root: View,
        val name: TextView,
        val addr: TextView,
        val dot: View,
    ) : RecyclerView.ViewHolder(root)

    /** §3.1 v2.1 列表行 holder（字段同磁贴；入口为静态文字，整行可点）。 */
    class RowHolder(
        val root: View,
        val name: TextView,
        val addr: TextView,
        val dot: View,
    ) : RecyclerView.ViewHolder(root)

    override fun getItemViewType(position: Int): Int = if (tileMode) VIEW_TILE else VIEW_ROW

    override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): RecyclerView.ViewHolder {
        val inflater = LayoutInflater.from(parent.context)
        return if (viewType == VIEW_ROW) {
            val v = inflater.inflate(R.layout.item_host_row, parent, false)
            RowHolder(v, v.findViewById(R.id.rowName), v.findViewById(R.id.rowAddr), v.findViewById(R.id.rowDot))
        } else {
            val v = inflater.inflate(R.layout.item_host_tile, parent, false)
            TileHolder(v, v.findViewById(R.id.tileName), v.findViewById(R.id.tileAddr), v.findViewById(R.id.tileDot))
        }
    }

    override fun onBindViewHolder(holder: RecyclerView.ViewHolder, position: Int) {
        val d = items[position]
        val dotRes = if (connectedAddr != null && d.addr == connectedAddr) {
            R.drawable.dot_connected
        } else {
            R.drawable.dot_success
        }
        when (holder) {
            is TileHolder -> {
                holder.name.text = d.name
                holder.addr.text = d.addr
                holder.root.isSelected = d.id == selectedId
                holder.dot.setBackgroundResource(dotRes)
                // v0.17.3 遥控/平板适配 B①：非触摸设备（投影仪/TV）磁贴可聚焦（D-pad 二维导航，
                // GridLayoutManager 对 focusable item 自动）；触摸手机保持不可聚焦（点按焦点/焦点环
                // 会改变 v0.17.2 基线视觉 → 零回归）。焦点态视觉 = bg_host_tile focused 项。
                holder.root.isFocusable = !holder.root.isInTouchMode
                holder.root.setOnClickListener { onTileClick(d) }
            }
            is RowHolder -> {
                holder.name.text = d.name
                holder.addr.text = d.addr
                holder.dot.setBackgroundResource(dotRes)
                holder.root.isFocusable = !holder.root.isInTouchMode // v0.17.3 遥控适配：非触摸设备可聚焦（磁贴同口径）
                holder.root.setOnClickListener { onTileClick(d) }
            }
        }
    }

    override fun getItemCount(): Int = items.size

    private companion object {
        const val VIEW_TILE = 0
        const val VIEW_ROW = 1
    }
}
