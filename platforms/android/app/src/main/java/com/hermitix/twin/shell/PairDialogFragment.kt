package com.hermitix.twin.shell

import android.app.Dialog
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.os.Bundle
import android.view.View
import android.view.ViewGroup
import android.view.Window
import android.widget.Button
import android.widget.EditText
import android.widget.TextView
import androidx.fragment.app.DialogFragment
import kotlin.math.min

/**
 * P10 §3.3 配对居中卡（DialogFragment）：标题「输入配对码」+ 主机名 + 6 位等宽输入 +
 * 确认（accent）/取消；错误 = 卡内 danger 小字（不用系统弹窗）。
 *
 * 分工：本卡只采集输入与呈现结果；连接动作（后台 FFI 线程 connect）在 MainActivity。
 * 失败回卡内重试（PinMismatch「可立即重试」语义，F-DIS-004）。
 *
 * 取舍：D3 单字段 6 位（6 格自动前移 = 打磨项）；D4 校验谓词与 fc10077 逐字一致
 * （length==6 且全 isDigit——全角数字过 UI 校验、由主机拒 0x1003，行为零变化）。
 */
class PairDialogFragment : DialogFragment() {

    interface Listener {
        /** 确认（已过 6 位校验）：addr = 目标地址，pin = 配对码。 */
        fun onPairConfirm(addr: String, pin: String)
    }

    private lateinit var hostName: String
    private lateinit var targetAddr: String
    private lateinit var pinField: EditText
    private lateinit var hintView: TextView
    private lateinit var confirmButton: Button

    companion object {
        private const val ARG_HOST = "host_name"
        private const val ARG_ADDR = "addr"

        fun newInstance(hostName: String, addr: String): PairDialogFragment =
            PairDialogFragment().apply {
                arguments = Bundle().apply {
                    putString(ARG_HOST, hostName)
                    putString(ARG_ADDR, addr)
                }
            }
    }

    override fun onCreateDialog(savedInstanceState: Bundle?): Dialog {
        hostName = arguments?.getString(ARG_HOST).orEmpty()
        targetAddr = arguments?.getString(ARG_ADDR).orEmpty()
        val dialog = Dialog(requireActivity())
        dialog.requestWindowFeature(Window.FEATURE_NO_TITLE)
        val view = layoutInflater.inflate(R.layout.dialog_pairing, null)
        dialog.setContentView(view)
        dialog.window?.apply {
            setBackgroundDrawable(ColorDrawable(Color.TRANSPARENT))
            val density = resources.displayMetrics.density
            val maxW = (360 * density).toInt()               // §3.3：宽 ≤360
            val screenW = resources.displayMetrics.widthPixels
            setLayout(min(maxW, screenW - (32 * density).toInt()), ViewGroup.LayoutParams.WRAP_CONTENT)
        }
        view.findViewById<TextView>(R.id.pairHost).text = hostName
        pinField = view.findViewById(R.id.pairPin)
        hintView = view.findViewById(R.id.pairHint)
        confirmButton = view.findViewById(R.id.pairConfirm)
        view.findViewById<Button>(R.id.pairCancel).setOnClickListener { dismiss() }
        confirmButton.setOnClickListener { tryConfirm() }
        pinField.setOnEditorActionListener { _, _, _ -> tryConfirm(); true }
        return dialog
    }

    private fun tryConfirm() {
        val pin = pinField.text.toString()
        // fc10077 校验与话术原样（零功能回归）：
        if (pin.length != 6 || pin.any { !it.isDigit() }) {
            showHint("请输入主机界面展示的 6 位数字配对码", true)
            return
        }
        (activity as? Listener)?.onPairConfirm(targetAddr, pin)
    }

    /** MainActivity 发起连接时调用：清错误、确认钮进入「正在连接」禁用态。 */
    fun setConnecting() {
        hintView.visibility = View.GONE
        confirmButton.isEnabled = false
        confirmButton.text = "正在连接…"
    }

    /** MainActivity 连接失败时调用：卡内 danger 小字（ErrorText.describe 话术，单 0x 前缀）。 */
    fun showError(text: String) {
        confirmButton.isEnabled = true
        confirmButton.text = "确认"
        showHint(text, true)
    }

    private fun showHint(text: String, error: Boolean) {
        hintView.visibility = View.VISIBLE
        hintView.text = text
        hintView.setTextColor(
            resources.getColor(if (error) R.color.danger else R.color.text2, requireContext().theme))
    }
}
