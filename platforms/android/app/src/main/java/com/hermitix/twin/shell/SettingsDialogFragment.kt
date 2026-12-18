package com.hermitix.twin.shell

import android.app.Activity
import android.app.Dialog
import android.content.Intent
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.net.Uri
import android.os.Bundle
import android.util.Log
import android.view.View
import android.view.ViewGroup
import android.view.Window
import android.widget.Button
import android.widget.FrameLayout
import android.widget.ScrollView
import android.widget.Switch
import android.widget.TextView
import androidx.activity.result.contract.ActivityResultContracts
import androidx.fragment.app.DialogFragment
import kotlin.math.min

/**
 * P10 §3.4 设置模态面板（壳变体）：入口 = 流化 overlay gear（无常驻导航）。
 * 分组卡片（surface）一行一项，开关用 accent（主题 colorControlActivated）。
 *
 * 条目（D9）：音频输出热开关 = session.setAudioEnabled（bindings 既有 API、client_start.rs
 * 「audio=false 只关门控不撤线程，可开」——协议零改动）+ 显示统计（§3.2 v2：overlay 统计行
 * 默认关；MainActivity 持久化并热注入 StreamOverlay）+ 主题行（§1.2 v3：浅色默认/深色/
 * 跟随系统 三态胶囊分段）+ 背景图片行（§3.6：选择图片/清除 + 状态行；复制入 filesDir
 * home-background.*、文件存在 = 持久化单一事实源——同 twin 语义）+ 关于（核心版本/当前会话）。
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

    /** §3.6 背景图片行状态（已设置：文件名/未设置；失败信息亦落此——设置行自足反馈，
     *  不占 MainActivity StatusPill 接线）。 */
    private var bgStatusView: TextView? = null

    /** §3.6 选择图片：GET_CONTENT + image MIME 过滤（原生图片选择器无法程序化点击——验证走预置文件
     *  trick；PickVisualMedia 需 activity 1.7+，本工程 fragment 1.6.2 传递依赖不保证 →
     *  GET_CONTENT 同语义替代，lead 任务书口径）。取消 = 静默（同 twin response≠Ok 口径）。 */
    private val pickImage = registerForActivityResult(
        ActivityResultContracts.StartActivityForResult()
    ) { result ->
        if (result.resultCode == Activity.RESULT_OK) {
            result.data?.data?.let { onPicked(it) }
        }
    }

    companion object {
        private const val TAG = "HermitixShell"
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
        // v0.17.3 平板/投影仪适配 A②/A③：宽 ≤360dp + 居中（窗口默认 gravity=center；平板上禁全屏拉伸，
        // 360 亦满足规格「maxWidth 如 480dp」上限口径）。高度 = 实测内容高校正屏高-48dp：投影仪横屏
        // 等矮屏（如 1080p@2.0 密度 → 540dp 高）内 ScrollView 滚动不裁切；手机 = 内容高，窗口尺寸与
        // 旧 WRAP_CONTENT 口径逐像素一致（零回归）。
        val density = resources.displayMetrics.density
        val width = min((360 * density).toInt(), resources.displayMetrics.widthPixels - (32 * density).toInt())
        val maxH = resources.displayMetrics.heightPixels - (48 * density).toInt()
        view.measure(
            View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
            View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED))
        val height = min(view.measuredHeight, maxH)
        val scroll = ScrollView(requireContext())
        scroll.addView(
            view,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
        dialog.setContentView(scroll)
        dialog.window?.apply {
            setBackgroundDrawable(ColorDrawable(Color.TRANSPARENT))
            setLayout(width, height)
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
        bindBackgroundRow(view)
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

    /** §3.6 背景图片行：状态刷新 + 选择/清除接线（行+状态+两按钮，与主题/统计行同模式）。
     *  复制/清除后复用 HomeBackground.apply 重物化首页层——gear 仅流化中存在，设置时
     *  首页隐藏，层物化不依赖可见性，断开回首页即生效。 */
    private fun bindBackgroundRow(view: View) {
        bgStatusView = view.findViewById(R.id.bgStatus)
        refreshBgStatus()
        view.findViewById<Button>(R.id.btnBgPick).setOnClickListener {
            pickImage.launch(
                Intent(Intent.ACTION_GET_CONTENT).apply {
                    type = "image/*"
                    addCategory(Intent.CATEGORY_OPENABLE)
                })
        }
        view.findViewById<Button>(R.id.btnBgClear).setOnClickListener {
            // 无图 = false 不当错误（同 twin clear 口径：按「未设置」提示）。
            HomeBackgroundStore.clear(requireContext())
            refreshBgStatus()
            HomeBackground.apply(requireActivity())
        }
    }

    /** 状态行刷新：文件存在 = 单一事实源（建页/选择/清除各刷一次——同 twin bg_refresh）。 */
    private fun refreshBgStatus() {
        val name = HomeBackgroundStore.imageFile(requireContext().filesDir)?.name
        bgStatusView?.text =
            if (name != null) "已设置：$name" else "未设置（使用主题背景色）"
    }

    /** 复制结果处理：成功 → 状态行 + 首页层重物化；失败 → 状态行报错（细节仅日志）。 */
    private fun onPicked(uri: Uri) {
        try {
            val target = HomeBackgroundStore.install(requireContext(), uri)
            refreshBgStatus()
            HomeBackground.apply(requireActivity())
            Log.i(TAG, "background installed: ${target.name}")
        } catch (e: Throwable) {
            Log.w(TAG, "background install failed", e)
            bgStatusView?.text = "设置失败：${e.message}"
        }
    }

    /** 热开关失败回滚 UI（抑制监听避免递归回调）。 */
    fun revertAudio(checked: Boolean) {
        suppressToggle = true
        audioSwitch.isChecked = checked
        suppressToggle = false
    }
}
