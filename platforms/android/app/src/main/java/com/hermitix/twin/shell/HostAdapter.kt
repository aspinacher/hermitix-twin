package com.hermitix.twin.shell

import android.view.LayoutInflater
import android.view.View
import android.view.ViewGroup
import android.widget.TextView
import androidx.recyclerview.widget.RecyclerView
import uniffi.hermitix.DeviceEntry

/**
 * P10 §3.1 HostTile 磁贴网格适配器（RecyclerView + GridLayoutManager；列数自适应 2-6，
 * span 数由 MainActivity 按容器宽度计算后设置）。
 *
 * 磁贴视觉/选中描边 = bg_host_tile selector（surface r14；selected/pressed = elevated + 2dp accent
 * 描边，D2：规范 2px 在 440dpi 近不可见，按 2dp 实现）。状态点（D7）：发现即在线 = success；
 * 已连接（DeviceEntry.addr == peerAddr）= accent；text2/离线 drawable 留档（v1 发现语义不可达）。
 */
class HostAdapter(
    private val onTileClick: (DeviceEntry) -> Unit,
) : RecyclerView.Adapter<HostAdapter.TileHolder>() {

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

    override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): TileHolder {
        val v = LayoutInflater.from(parent.context).inflate(R.layout.item_host_tile, parent, false)
        return TileHolder(v, v.findViewById(R.id.tileName), v.findViewById(R.id.tileAddr), v.findViewById(R.id.tileDot))
    }

    override fun onBindViewHolder(holder: TileHolder, position: Int) {
        val d = items[position]
        holder.name.text = d.name
        holder.addr.text = d.addr
        holder.root.isSelected = d.id == selectedId
        holder.dot.setBackgroundResource(
            if (connectedAddr != null && d.addr == connectedAddr) R.drawable.dot_connected else R.drawable.dot_success)
        holder.root.setOnClickListener { onTileClick(d) }
    }

    override fun getItemCount(): Int = items.size
}
