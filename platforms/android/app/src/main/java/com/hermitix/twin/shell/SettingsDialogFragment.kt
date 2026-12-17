package com.hermitix.twin.shell

import android.app.Dialog
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.os.Bundle
import android.view.View
import android.view.ViewGroup
import android.view.Window
import android.widget.Button
import android.widget.Switch
import android.widget.TextView
import androidx.fragment.app.DialogFragment
import kotlin.math.min

/**
 * P10 §3.4 设置模态面板（壳变体）：入口 = 流化 overlay gear（无常驻导航）。
 * 分组卡片（surface）一行一项，开关用 accent（主题 colorControlActivated）。
 *
 * 条目（D9）：音频输出热开关 = session.setAudioEnabled（bindings 既有 API、client_start.rs
 * 「audio=false 只关门控不撤线程，可开」——协议零改动）+ 显示统计（§3.2 v2：overlay 统计行
 * 默认关；MainActivity 持久化并热注入 StreamOverlay）+ 主题行（§1.2 v3：浅色默认/深色/
 * 跟随系统 三态胶囊分段）+ 关于（核心版本/当前会话）。
 * 「3s 自动」留首页标题栏：gear 仅流化中存在，未连接时自动刷新必须可达。
 *
 * 失败回滚：onAudioToggle 抛错时 MainActivity 调 revertAudio() 还原开关并 pill 报错；
 * 统计开关无 FFI 副作用（纯呈现 + 持久化），无需回滚。
 */
class SettingsDialogFragment : DialogFragment() {

    interface Listener {
        fun onAudioToggle(on: Boolean)

        /** §3.2 v2：「显示统计」开关（MainActivity 持久化 + 热注入 overlay）。 */
        fun onStatsToggle(on: Boolean)

        /** §1.2 v3：主题行三态切换（浅色/深色/跟随系统；MainActivity 持久化 + recreate 生效）。 */
        fun onThemeChange(choice: ThemeChoice)
    }

    private lateinit var audioSwitch: Switch
    private var suppressToggle = false

    companion object {
        private const val ARG_CORE_VERSION = "core_version"
        private const val ARG_SESSION_INFO = "session_info"
        private const val ARG_AUDIO_ON = "audio_on"
        private const val ARG_STATS_ON = "stats_on"
        private const val ARG_THEME = "theme_choice"

        fun newInstance(
            coreVersion: String,
            sessionInfo: String,
            audioOn: Boolean,
            statsOn: Boolean,
            themeId: String,
        ): SettingsDialogFragment =
            SettingsDialogFragment().apply {
                arguments = Bundle().apply {
                    putString(ARG_CORE_VERSION, coreVersion)
                    putString(ARG_SESSION_INFO, sessionInfo)
                    putBoolean(ARG_AUDIO_ON, audioOn)
                    putBoolean(ARG_STATS_ON, statsOn)
                    putString(ARG_THEME, themeId)
                }
            }
    }

    override fun onCreateDialog(savedInstanceState: Bundle?): Dialog {
        val dialog = Dialog(requireActivity())
        dialog.requestWindowFeature(Window.FEATURE_NO_TITLE)
        val view = layoutInflater.inflate(R.layout.dialog_settings, null)
        dialog.setContentView(view)
        dialog.window?.apply {
            setBackgroundDrawable(ColorDrawable(Color.TRANSPARENT))
            val density = resources.displayMetrics.density
            val maxW = (360 * density).toInt()
            val screenW = resources.displayMetrics.widthPixels
            setLayout(min(maxW, screenW - (32 * density).toInt()), ViewGroup.LayoutParams.WRAP_CONTENT)
        }
        audioSwitch = view.findViewById(R.id.setAudio)
        audioSwitch.isChecked = arguments?.getBoolean(ARG_AUDIO_ON) ?: true
        audioSwitch.setOnCheckedChangeListener { _, checked ->
            if (!suppressToggle) (activity as? Listener)?.onAudioToggle(checked)
        }
        val statsSwitch = view.findViewById<Switch>(R.id.setStats)
        statsSwitch.isChecked = arguments?.getBoolean(ARG_STATS_ON) ?: false
        statsSwitch.setOnCheckedChangeListener { _, checked ->
            (activity as? Listener)?.onStatsToggle(checked)
        }
        // §1.2 v3：主题行（三态胶囊分段；着色/点击见 bindThemeSegments）。
        bindThemeSegments(view, ThemeChoice.fromId(arguments?.getString(ARG_THEME)))
        view.findViewById<TextView>(R.id.setCoreVersion).text =
            arguments?.getString(ARG_CORE_VERSION).orEmpty()
        view.findViewById<TextView>(R.id.setSessionInfo).text =
            arguments?.getString(ARG_SESSION_INFO).orEmpty()
        view.findViewById<Button>(R.id.settingsDone).setOnClickListener { dismiss() }
        return dialog
    }

    /** §1.2 v3/§3.4 F5：主题三态胶囊分段——选中 = accent 底 + on_accent 白字；未选中 =
     *  elevated 底 + text2 灰字（F5 口径）。点击即交 MainActivity（持久化 + recreate），
     *  面板随 Activity 销毁，无需本地回显。 */
    private fun bindThemeSegments(view: View, current: ThemeChoice) {
        val segments = listOf(
            ThemeChoice.LIGHT to view.findViewById<TextView>(R.id.segThemeLight),
            ThemeChoice.DARK to view.findViewById<TextView>(R.id.segThemeDark),
            ThemeChoice.AUTO to view.findViewById<TextView>(R.id.segThemeAuto),
        )
        for ((choice, tv) in segments) {
            val selected = choice == current
            tv.setBackgroundResource(
                if (selected) R.drawable.bg_segment_selected else R.drawable.bg_segment_unselected)
            tv.setTextColor(tv.context.getColor(if (selected) R.color.on_accent else R.color.text2))
            tv.setOnClickListener {
                if (choice != current) (activity as? Listener)?.onThemeChange(choice)
            }
        }
    }

    /** 热开关失败回滚 UI（抑制监听避免递归回调）。 */
    fun revertAudio(checked: Boolean) {
        suppressToggle = true
        audioSwitch.isChecked = checked
        suppressToggle = false
    }
}
