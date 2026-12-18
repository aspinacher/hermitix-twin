package com.hermitix.twin.shell

import android.content.Context
import android.content.res.Configuration
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.view.KeyEvent
import android.view.View
import android.widget.Button
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.ImageButton
import android.widget.ImageView
import android.widget.Switch
import android.widget.TextView
import androidx.fragment.app.FragmentActivity
import androidx.recyclerview.widget.GridLayoutManager
import androidx.recyclerview.widget.RecyclerView
import java.io.File
import uniffi.hermitix.AppEntry
import uniffi.hermitix.DeviceEntry
import uniffi.hermitix.HermitixFfiException
import uniffi.hermitix.Session
import uniffi.hermitix.connect
import uniffi.hermitix.coreVersion
import uniffi.hermitix.listHosts

/**
 * Hermitix Twin — Android Kotlin 壳主控制器（P9 功能语义 → P10 Moonlight 风格化）。
 *
 * 职责：单 Activity（浏览页磁贴网格 / 流化页全屏视频+overlay / StatusPill）+ 连接生命周期
 * （connect → startMedia → 运行中回调 → stopMedia / onSessionLost）+ 错误话术分流。
 * 行为语义逐条对齐 platforms/macos/ShellController.swift（其又循鸿蒙 demo）：
 * 版本自检 → 发现（listHosts 1500ms + 3s 轮询）→ PIN 6 位校验（配对卡内）→ 连接 → 会话信息。
 *
 * P10（docs/design/UI-moonlight-style.md §4 Android 映射）：深色主题；GridLayoutManager HostTile
 * 磁贴网格；流化全屏优先 + overlay 3s 自隐；配对 DialogFragment 居中卡；设置模态面板（gear）；
 * 状态行 → StatusPill。fc10077 健壮性语义原样保留：statusHoldUntilMs 6s 保持窗 + pollSetStatus
 * 让路（pill 是呈现、hold 是时序）、单前缀 0x 话术、configChanges R1 语义（manifest 未动）。
 *
 * P10 ②e（spec v2 §3.0 两级导航，契约修正版 lead 裁决 2026-12-17）：连接成功 → 立即 startMedia
 * （管线起；list_apps/start_app 有 started 门——命令回执需分发线程在线）→ 视频不上屏、显示应用
 * 网格页（「桌面」磁贴首位 + 目录条目）→ 点磁贴 start_app 成功才进流化；目录查询失败 = 自动
 * 串流桌面 + 降级 pill。音频门控网格期关、进流化按用户设置开。
 *
 * 线程纪律：本类全部状态与 UI 只在主线程读写；阻塞型 FFI（listHosts/connect，秒级）
 * 一律后台线程执行，结果 marshal 回主线程。
 */
class MainActivity : FragmentActivity(), PairDialogFragment.Listener, SettingsDialogFragment.Listener {

    // ---- FFI 会话状态（仅主线程读写）----
    private var session: Session? = null
    private var mediaSink: ShellMediaSink? = null
    private val devices = mutableListOf<DeviceEntry>()
    private var selectedDeviceID: String? = null
    private var isRefreshing = false
    private var isBusy = false
    private var isShuttingDown = false
    private var pollRunnable: Runnable? = null

    /** ②e：start_app 在途旗标——核心单槽后到覆盖无请求关联（client lib.rs 并发口径），防双击串扰。 */
    private var isSwitchingApp = false

    /** 输入发送失败提示的限速时间戳（ms）：高频事件不刷屏（同 macOS 2s 限速）。 */
    private var lastSendErrorAt = 0L

    /**
     * 轮询状态行保持窗口（ms，uptimeMillis 口径）：teardown（断开/会话终断）或连接失败后设入，
     * 窗口内轮询/刷新的状态写入让路——保证「会话已断开（0x…）…」这类可操作消息至少
     * 可见数秒，不再被 3s 轮询的「未发现主机」瞬间冲掉（阶段3b R3 缺陷修复，fc10077 原样）。
     * P10：pill 是呈现、hold 是时序——本窗语义原样，pollSetStatus 改写为写 StatusPill。
     */
    private var statusHoldUntilMs = 0L

    /** 已连接对端地址（peerAddr）：overlay 主机名 + 磁贴已连接状态点口径；"" = 未连接。 */
    private var sessionHostLabel = ""

    /** 核心版本缓存（设置面板「关于」用）。 */
    private var coreVersionCache: String? = null

    /** 音频热开关最近成功值（设置面板初始态）。 */
    private var lastAudioOn = true

    /** §3.2 v2：overlay 统计行开关持久化（SharedPreferences 平台既有机制，默认关）。 */
    private val prefs by lazy { getSharedPreferences(PREFS_NAME, MODE_PRIVATE) }

    private fun overlayStatsVisible(): Boolean = prefs.getBoolean(KEY_OVERLAY_STATS, false)

    // ---- 协作对象 ----
    private val audioOutput = AudioOutput()
    private var videoRenderer: VideoRenderer? = null
    private var inputBridge: InputBridge? = null
    private val uiHandler = Handler(Looper.getMainLooper())

    // ---- UI ----
    private lateinit var subtitleView: TextView
    private lateinit var refreshButton: Button
    private lateinit var autoRefreshCheck: Switch
    private lateinit var deviceGrid: RecyclerView
    private lateinit var emptyView: TextView
    private lateinit var addrField: EditText
    private lateinit var manualConnectButton: Button
    private lateinit var homeContent: View
    private lateinit var streamLayer: View
    private lateinit var videoArea: FrameLayout
    private lateinit var imageView: ImageView
    private lateinit var placeholderView: TextView
    private lateinit var hostAdapter: HostAdapter
    // ②e 应用网格页（appGridLayer，activity_main.xml）
    private lateinit var gridLayer: View
    private lateinit var appGridSubtitle: TextView
    private lateinit var appGridProgress: TextView
    private lateinit var appGrid: RecyclerView
    private lateinit var appGridAdapter: AppGridAdapter
    private lateinit var overlay: StreamOverlay
    private lateinit var pill: StatusPill
    private var statsRunnable: Runnable? = null

    // MARK: - 启动

    /**
     * §1.2 v3 主题物化（资源层，先于 onCreate）：读持久三态 → 覆写 uiMode。
     * LIGHT → NIGHT_NO（values/ 浅板）；DARK → NIGHT_YES（values-night/ 暗板）；
     * AUTO → 不覆写，跟随系统深色模式（values-night 自动命中）。
     * 生效路径：设置行切换 → ThemeStore.set → recreate()（本方法带新值重跑）。
     * 仅改资源配置——FFI/生命周期/会话语义零影响（onDestroy 既有 teardown 兜底）。 */
    override fun attachBaseContext(newBase: Context) {
        val choice = ThemeStore.get(newBase)
        if (choice == ThemeChoice.AUTO) {
            super.attachBaseContext(newBase)
            return
        }
        val nightFlag =
            if (choice == ThemeChoice.LIGHT) Configuration.UI_MODE_NIGHT_NO
            else Configuration.UI_MODE_NIGHT_YES
        val conf = Configuration(newBase.resources.configuration)
        conf.uiMode = (conf.uiMode and Configuration.UI_MODE_NIGHT_MASK.inv()) or nightFlag
        super.attachBaseContext(newBase.createConfigurationContext(conf))
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // JNA 库名覆盖：uniffi 0.29 生成代码默认找 "uniffi_hermitix" 库
        // （hermitix.kt:373-379，componentName="hermitix"），而本工程产物为
        // libhermitix_bindings.so（cargo crate 名）→ 首次触碰 FFI 前必须覆盖。
        System.setProperty("uniffi.component.hermitix.libraryOverride", "hermitix_bindings")
        setContentView(R.layout.activity_main)
        bindViews()
        setupGrid()
        setupAppGrid()
        wireControls()
        HomeBackground.apply(this) // §3.6 首页背景：启动文件在位判定 + 物化（设置行选择/清除复用同一入口；HomeBackground.kt）
        setupVideoArea()
        videoRenderer = VideoRenderer(imageView, placeholderView)
        inputBridge = InputBridge(
            videoView = { videoArea },
            onSendFailure = { e -> reportSendError(e) })
        overlay = StreamOverlay(
            findViewById(R.id.streamOverlay),
            findViewById(R.id.overlayHost),
            findViewById(R.id.overlayStats),
            uiHandler)
        // §3.2 v2：统计行默认隐藏；持久值注入（设置面板「显示统计」开关热切）。configChanges
        // 已声明（R1）旋转不重建，无需 savedInstanceState 分支。
        overlay.statsEnabled = overlayStatsVisible()
        // v0.17.3 B⑥ 遥控：overlay 自动隐藏（3s 窗尽）后焦点回视频区（输入采集恢复；触摸端无视觉影响）。
        overlay.onHidden = { videoArea.requestFocus() }
        pill = StatusPill(findViewById(R.id.statusPill), uiHandler)
        // 版本自检（循鸿蒙 demo aboutToAppear / macOS 壳 start）：dylib 缺失、
        // JNA/jnidispatch 加载失败、契约/校验和失配都会在此暴露——捕获后仍展示 UI（便于排障）。
        try {
            val ver = coreVersion()
            coreVersionCache = ver
            subtitleView.text = "core $ver"
            setStatus("core $ver——点击主机磁贴，输入 6 位配对码")
        } catch (e: Throwable) {
            subtitleView.text = "核心库加载失败"
            setStatusSticky("核心库加载失败：${e.message}")
            Log.e(TAG, "coreVersion failed", e)
        }
        autoRefreshCheck.isChecked = true
        startPolling()
        refreshDevices(manual = false)
    }

    private fun bindViews() {
        subtitleView = findViewById(R.id.subtitle)
        refreshButton = findViewById(R.id.refresh)
        autoRefreshCheck = findViewById(R.id.autoRefresh)
        deviceGrid = findViewById(R.id.deviceGrid)
        emptyView = findViewById(R.id.emptyView)
        emptyView.text = EMPTY_LIST_TEXT
        addrField = findViewById(R.id.addr)
        manualConnectButton = findViewById(R.id.manualConnect)
        homeContent = findViewById(R.id.homeContent)
        streamLayer = findViewById(R.id.streamLayer)
        // P10：输入采集面 = streamLayer 本体（全屏视频区；overlay 非按钮区域触摸穿透至此，零回归）。
        videoArea = findViewById(R.id.streamLayer)
        imageView = findViewById(R.id.video)
        placeholderView = findViewById(R.id.videoPlaceholder)
        gridLayer = findViewById(R.id.appGridLayer)
        appGridSubtitle = findViewById(R.id.appGridSubtitle)
        appGridProgress = findViewById(R.id.appGridProgress)
        appGrid = findViewById(R.id.appGrid)
    }

    /// §3.1 网格 + §3.1 v2.1 视图切换接线：分段 UI/持久化/布局换装（平铺 Grid ⇄ 列表行）
    /// span 规则集中 AdaptiveLayout（v0.17.3：onConfigurationChanged 重算）。
    private fun setupGrid() {
        hostAdapter = HostAdapter { d -> deviceTileClicked(d) }
        deviceGrid.adapter = hostAdapter
        DeviceViewToggle.attach(this, deviceGrid, hostAdapter)
    }

    /// ②e AppTile 网格：GridLayoutManager + AppGridAdapter；列数自适应 2-6（span 规则集中 AdaptiveLayout）。
    /// 返回键 = 断开回主机列表（网格页必有会话；无会话放行，
    /// 与流化页返回语义一致）。焦点：enterGridMode 时 requestFocus（键监听承接返回键，videoArea 同法）。
    private fun setupAppGrid() {
        appGridAdapter = AppGridAdapter { e -> appTileClicked(e) }
        appGrid.layoutManager = GridLayoutManager(this, 2)
        appGrid.adapter = appGridAdapter
        AdaptiveLayout.applyAppGrid(appGrid)
        gridLayer.isFocusable = true
        gridLayer.isFocusableInTouchMode = true
        gridLayer.setOnKeyListener { _, keyCode, event ->
            if (keyCode == KeyEvent.KEYCODE_BACK && event.action == KeyEvent.ACTION_DOWN && session != null) {
                disconnectClicked()
                return@setOnKeyListener true
            }
            false
        }
    }

    private fun wireControls() {
        refreshButton.setOnClickListener {
            pill.clear() // §3.5：用户动作清除驻留错误
            refreshDevices(manual = true)
        }
        autoRefreshCheck.setOnCheckedChangeListener { _, checked ->
            if (checked) startPolling() else stopPolling()
        }
        manualConnectButton.setOnClickListener { manualConnectClicked() }
        findViewById<Button>(R.id.btnDisconnect).setOnClickListener {
            pill.clear()
            disconnectClicked()
        }
        findViewById<ImageButton>(R.id.btnGear).setOnClickListener {
            pill.clear()
            openSettings()
        }
        // v0.17.3 B③ 遥控默认焦点：非触摸设备（投影仪/TV）启动聚焦刷新钮；触摸手机不聚焦（v0.17.2 基线零回归）。
        refreshButton.post { if (!refreshButton.isInTouchMode) refreshButton.requestFocus() }
    }

    /// 视频区：黑底容器 + 接受焦点（连接后 requestFocus，避免按键焦点停留在输入框）。
    private fun setupVideoArea() {
        videoArea.isFocusable = true
        videoArea.isFocusableInTouchMode = true
        videoArea.setOnKeyListener { _, keyCode, event ->
            // §3.2：返回键 = 退出流化（断开并回浏览页）；无会话 → 放行系统默认（退出应用）。
            if (keyCode == KeyEvent.KEYCODE_BACK && event.action == KeyEvent.ACTION_DOWN) {
                if (session != null) {
                    disconnectClicked()
                    return@setOnKeyListener true
                }
                return@setOnKeyListener false
            }
            // v0.17.3 B⑥ 遥控：overlay 未持焦时 D-pad 键 = 显 overlay + 焦点交断开钮；
            // overlay 持焦时放行（焦点导航/DPAD_CENTER 标准点击），输入采集语义不变。
            if (event.action == KeyEvent.ACTION_DOWN && AdaptiveLayout.isDpadKey(keyCode) && !overlay.hasFocus()) {
                overlay.touch()
                findViewById<Button>(R.id.btnDisconnect).requestFocus()
                return@setOnKeyListener true
            }
            val bridge = inputBridge ?: return@setOnKeyListener false
            if (event.action == KeyEvent.ACTION_DOWN) bridge.handleKeyDown(event) else bridge.handleKeyUp(event)
        }
        videoArea.setOnTouchListener { v, event ->
            // §3.2：触摸显示 overlay（3s 自隐）；输入事件照常转发（输入采集零回归）。
            overlay.touch()
            inputBridge?.handleTouch(event, v) ?: false
        }
        videoArea.setOnGenericMotionListener { _, event ->
            overlay.touch()
            inputBridge?.handleGenericMotion(event, videoArea) ?: false
        }
    }

    // MARK: - 设备发现

    private fun startPolling() {
        stopPolling()
        // 每 3s 触发一次 listHosts(1500)：每次会起/停一轮 mDNS 浏览（核心语义），
        // 3s 是鸿蒙 demo 建议节奏；刷新进行中时本轮跳过（refreshDevices 自守）。
        val r = object : Runnable {
            override fun run() {
                refreshDevices(manual = false)
                uiHandler.postDelayed(this, POLL_INTERVAL_MS)
            }
        }
        pollRunnable = r
        uiHandler.postDelayed(r, POLL_INTERVAL_MS)
    }

    private fun stopPolling() {
        pollRunnable?.let { uiHandler.removeCallbacks(it) }
        pollRunnable = null
    }

    /** 刷新设备列表：listHosts 阻塞 1500ms（mDNS 轮询窗，核心钳制 250ms-10s），必须离开主线程。 */
    private fun refreshDevices(manual: Boolean) {
        if (isRefreshing || isShuttingDown) {
            if (manual && session == null) pollSetStatus("正在扫描，请稍候…")
            return
        }
        isRefreshing = true
        if (manual) {
            refreshButton.isEnabled = false
            refreshButton.text = "扫描中…"
        }
        Thread {
            val result = runCatching { listHosts(LIST_HOSTS_TIMEOUT_MS) }
                // 调试钩子（DebugFakeHost，adb setprop 门控）：追加假主机供磁贴视觉验证；
                // 属性未设 = 原列表不变，release 行为零影响。注进列表使状态行按含假主机计数。
                .map { raw -> if (DebugFakeHost.enabled(applicationContext)) raw + DebugFakeHost.fakeEntry() else raw }
            uiHandler.post {
                if (isShuttingDown) return@post
                isRefreshing = false
                if (manual) {
                    refreshButton.isEnabled = true
                    refreshButton.text = "立即刷新"
                }
                result.fold(
                    onSuccess = { list ->
                        devices.clear()
                        devices.addAll(list)
                        // 选中设备可能已消失：保留 id，列表里找不到再清空（同 macOS 壳）。
                        val sel = selectedDeviceID
                        if (sel != null && list.none { it.id == sel }) {
                            selectedDeviceID = null
                        }
                        reloadGrid()
                        // 状态行留给会话事件（shell-statusline-fix）：已连接时轮询/刷新只更新
                        // 设备列表区——空结果的「未发现主机」不得冲掉已连接文案。未连接态行为不变。
                        if (session == null) {
                            pollSetStatus(
                                if (list.isEmpty()) {
                                    "未发现主机：确认对方已选择「我要投屏」"
                                } else {
                                    "发现 ${list.size} 台主机：点击磁贴输入配对码"
                                })
                        }
                    },
                    onFailure = { e ->
                        if (session == null) {
                            pollSetStatus(
                                if (e is HermitixFfiException) {
                                    ErrorText.describe(e, "发现")
                                } else {
                                    "发现失败：${e.message}"
                                })
                        }
                    })
            }
        }.start()
    }

    private fun reloadGrid() {
        emptyView.visibility = if (devices.isEmpty()) View.VISIBLE else View.GONE
        hostAdapter.submit(devices, selectedDeviceID, connectedAddrOrNull())
    }

    private fun connectedAddrOrNull(): String? = sessionHostLabel.ifEmpty { null }

    /// 磁贴点击 = 选中 + 打开配对卡（§3.3；选中高亮取消后保留，2dp accent 描边）。
    private fun deviceTileClicked(d: DeviceEntry) {
        if (session != null) return
        selectedDeviceID = d.id
        hostAdapter.submit(devices, selectedDeviceID, connectedAddrOrNull())
        pill.clear() // §3.5：用户动作清除驻留错误
        openPairDialog(d.name, d.addr)
    }

    /// 「连接」钮：手动地址优先（绕过 mDNS——模拟器 slirp 不过组播；真机 mDNS 失效场景同样需要），
    /// 否则用选中磁贴。两者都打开同一配对卡（§3.3）。
    private fun manualConnectClicked() {
        if (session != null) return
        pill.clear()
        val manualAddr = addrField.text.toString().trim()
        if (manualAddr.isNotEmpty()) {
            if (!manualAddr.matches(Regex("^[A-Za-z0-9_.\\-]+:\\d{1,5}$"))) {
                setStatusSticky("手动地址格式应为 ip:port（如 10.0.2.2:48010）")
                return
            }
            openPairDialog(manualAddr, manualAddr)
            return
        }
        val device = devices.firstOrNull { it.id == selectedDeviceID }
        if (device == null) {
            setStatusSticky("请先点击主机磁贴选择，或填写手动地址（ip:port）")
            return
        }
        openPairDialog(device.name, device.addr)
    }

    private fun openPairDialog(hostName: String, addr: String) {
        PairDialogFragment.newInstance(hostName, addr).show(supportFragmentManager, TAG_PAIR_DIALOG)
    }

    private fun pairDialog(): PairDialogFragment? =
        supportFragmentManager.findFragmentByTag(TAG_PAIR_DIALOG) as? PairDialogFragment

    // MARK: - 连接生命周期

    override fun onPairConfirm(addr: String, pin: String) {
        if (isBusy || session != null) return
        isBusy = true
        pairDialog()?.setConnecting()
        setStatus("正在连接 $addr …")
        Thread {
            // connect = 同步握手（X25519 + PIN 校验往返；不可达约 3s 超时归 Network 域）。
            // 阶段 1b：持久身份存储位 = filesDir/hermitix（exe 目录 nativeLibraryDir
            // 只读，身份必须落应用私有 files 目录）。
            val identityDir = File(filesDir, "hermitix").apply { mkdirs() }.absolutePath
            val result = runCatching { connect(addr, pin, identityDir) }
            uiHandler.post {
                if (isShuttingDown) return@post
                isBusy = false
                result.fold(
                    onSuccess = { s ->
                        pairDialog()?.dismiss()
                        onConnected(s)
                    },
                    onFailure = { e ->
                        // 连接失败（含 PinMismatch 0x1003）同属可操作消息：保持窗口防轮询瞬冲（fc10077 原样）。
                        statusHoldUntilMs = android.os.SystemClock.uptimeMillis() + 6000L
                        val text = if (e is HermitixFfiException) {
                            ErrorText.describe(e, "连接")
                        } else {
                            "连接失败：${e.message}"
                        }
                        setStatusSticky(text)
                        pairDialog()?.showError(text) // §3.3：错误 = 卡内 danger 小字，可立即重试
                    })
            }
        }.start()
    }

    private fun onConnected(s: Session) {
        session = s
        sessionHostLabel = s.peerAddr()
        val sink = ShellMediaSink(
            renderer = videoRenderer!!,
            audio = audioOutput,
            ui = uiHandler,
            // 会话类非致命消息（视频错误/Nack）= 驻留 pill（下次动作/替换清除）。
            statusHandler = { text -> setStatusSticky(text) },
            lostHandler = { code, message -> handleSessionLost(code, message) })
        mediaSink = sink
        videoRenderer!!.reset()
        placeholderView.visibility = View.VISIBLE // 重连首帧前显占位（VideoRenderer 到帧即隐）
        // 音频引擎先于 startMedia 启动：环形缓冲就绪后 Rust 音频线程才有落点（同 macOS 壳）。
        audioOutput.start()?.let { msg ->
            setStatusSticky("音频引擎启动失败（仅视频）：$msg")
        }
        // ②e 契约修正版（lead 裁决 2026-12-17，与 macOS 端一致）：握手成功立即起管线——
        // list_apps/start_app 均有 started 门（命令回执需分发线程在线，hermitix-client
        // lib.rs:333/419），网格页查询与磁贴切换都依赖管线在场。音频门控 = 关（网格浏览
        // 期间不出声），进流化时按用户设置开（set_audio_enabled 热切）。主机缺省采桌面、
        // 视频不上屏——「不自动起桌面流」按 UI 口径成立。带宽代价（网格期主机在采桌面编码）
        // = v1 接受（暂停采集优化 = backlog）。
        try {
            s.startMedia(sink, false)
        } catch (e: Throwable) {
            // 启动媒体失败：会话保留（可再 start），v1 简化为提示后由用户断开重连。
            setStatusSticky(
                if (e is HermitixFfiException) {
                    ErrorText.describe(e, "启动媒体")
                } else {
                    "启动媒体失败：${e.message}"
                })
            inputBridge?.setEnabled(false)
            return
        }
        inputBridge?.updateSession(s)
        inputBridge?.setEnabled(false) // 输入仅流化期有意义：进流化时开（②e 网格页不回传输入）
        enterGridMode()
        setStatus("已连接 ${s.peerAddr()} · 会话 ${s.sessionIdHex()}——选择应用或桌面开始串流")
    }

    /// §3.2 全屏优先 + ②e：streamLayer 覆盖全屏、home/grid 隐藏；overlay 立即显示、3s 自隐。
    /// 音频门控在此按用户设置开（网格期关；set_audio_enabled 热切语义，client lib.rs:287——
    /// 关门期间分发不填缓冲、音频线程不投递，开门下一帧生效）。统计采样随进流化启动。
    private fun enterStreamMode() {
        homeContent.visibility = View.GONE
        gridLayer.visibility = View.GONE
        streamLayer.visibility = View.VISIBLE
        overlay.onConnected(sessionHostLabel, session?.epoch() ?: 0u)
        videoArea.requestFocus()
        session?.let { s ->
            runCatching { s.setAudioEnabled(lastAudioOn) }
                .onFailure { Log.w(TAG, "setAudioEnabled(stream enter) failed", it) }
        }
        startStatsTicker()
    }

    /// teardown 共用（断开/会话终断/销毁）：回浏览页；②e 网格层一并收起（会话终断可能发生在网格页）。
    private fun exitStreamMode() {
        overlay.stop()
        stopStatsTicker()
        streamLayer.visibility = View.GONE
        gridLayer.visibility = View.GONE
        homeContent.visibility = View.VISIBLE
    }

    // MARK: - ②e 应用网格（spec v2 §3.0 两级导航二级；契约修正版 lead 裁决 2026-12-17）

    /** 网格页显示：home/stream 隐藏、网格显示；后台查目录（listApps 阻塞 ≤5s，必须离开主线程）。
     *  降级路径（契约第 4 条）：查询失败（旧主机/超时/异常）→ 自动进流化（管线缺省采桌面）
     *  + 驻留 pill「应用目录不可用，已直接串流桌面」；错误细节仅日志，不阻塞用户。 */
    private fun enterGridMode() {
        homeContent.visibility = View.GONE
        streamLayer.visibility = View.GONE
        gridLayer.visibility = View.VISIBLE
        appGridSubtitle.text = "主机 $sessionHostLabel · 点磁贴开始串流（返回键回主机列表）"
        appGridProgress.text = APP_GRID_LOADING_TEXT
        appGridProgress.visibility = View.VISIBLE
        appGridAdapter.submit(emptyList())
        gridLayer.requestFocus()
        // ②e 列数自适应重算：onCreate 时本层 GONE（宽 0），层可见后才有真宽（AdaptiveLayout.post 等待）。
        AdaptiveLayout.applyAppGrid(appGrid)
        val s = session ?: return
        Thread {
            // 降级调试钩子（DebugAppListFail，adb 门控、默认关 = release 零影响）：模拟旧主机目录不可用。
            val result = runCatching {
                if (DebugAppListFail.enabled(applicationContext)) {
                    throw IllegalStateException("debug: fake app catalog failure (DebugAppListFail hook)")
                }
                s.listApps()
            }
            uiHandler.post {
                if (isShuttingDown || session == null) return@post // 查询期间销毁/会话终断
                result.fold(
                    onSuccess = { apps ->
                        appGridProgress.visibility = View.GONE
                        appGridAdapter.submit(apps)
                        setStatus(
                            if (apps.isEmpty()) "目录为空：仅「桌面」可串流（主机端可添加应用）"
                            else "发现 ${apps.size} 个应用 · 点磁贴开始串流")
                    },
                    onFailure = { e ->
                        Log.w(TAG, "listApps failed, fallback to desktop stream", e)
                        enterStreamMode()
                        setStatusSticky(DEGRADED_PILL_TEXT)
                    })
            }
        }.start()
    }

    /** ②e 磁贴点击 = start_app(id)（契约第 3 条）：成功才进流化；失败（应用未运行/无窗/超时/
     *  旧对端）= 驻留提示 + 留网格页不起流。桌面磁贴同路（id="desktop"，主机幂等切换受理，
     *  hostcmd.rs:87-90）。isSwitchingApp 防双击（核心单槽后到覆盖）。 */
    private fun appTileClicked(e: AppEntry) {
        val s = session ?: return
        if (isSwitchingApp || isShuttingDown) return
        isSwitchingApp = true
        pill.clear() // §3.5：用户动作清除驻留错误
        setStatusSticky("正在切换采集目标…")
        Thread {
            val result = runCatching { s.startApp(e.id) }
            uiHandler.post {
                isSwitchingApp = false
                if (isShuttingDown || session == null) return@post
                result.fold(
                    onSuccess = {
                        enterStreamMode()
                        setStatus("已连接 ${s.peerAddr()} · 会话 ${s.sessionIdHex()} · epoch ${s.epoch()}——点击视频区即可回传键鼠")
                    },
                    onFailure = { ex -> setStatusSticky(describeStartAppError(ex)) })
            }
        }.start()
    }

    /** start_app 失败话术：主机拒收文案直出（②c 口径：应用未运行/无可见窗口等可操作文案）。
     *  不复用 ErrorText.describe——其 Protocol 分支后缀（组合键/触摸 v2 门）不适用本操作。
     *  单前缀 0x（R4）。 */
    private fun describeStartAppError(e: Throwable): String = when (e) {
        is HermitixFfiException -> "启动应用失败（0x${ErrorText.hex(ErrorText.codeForDisplay(e))}）：${e.message}"
        else -> "启动应用失败：${e.message}"
    }

    private fun disconnectClicked() {
        if (session == null) {
            setStatusSticky("当前没有会话")
            return
        }
        // §3.2：断开按钮即确认、不再二次弹窗。
        teardownSession(finalStatus = "已断开（stopMedia 完成，可重新连接）")
    }

    /** 会话终断（Rust 分发线程 → 主线程）。v1 不自动重连（壳驱动语义，设计 §2.1/O2）。 */
    private fun handleSessionLost(code: UShort, message: String) {
        teardownSession(finalStatus =
            "会话已断开（0x${ErrorText.hex(code)}）：$message——请重新选择主机连接")
    }

    /** 停止媒体并复位全部会话态（断开按钮/会话终断/销毁共用）。 */
    private fun teardownSession(finalStatus: String?) {
        session?.let { s ->
            try {
                // stopMedia 幂等：停分发/音频/keepalive 三线程并 join（通常毫秒级）。
                s.stopMedia()
            } catch (e: Throwable) {
                Log.w(TAG, "stopMedia failed", e)
            }
        }
        session = null
        mediaSink = null
        sessionHostLabel = ""
        inputBridge?.setEnabled(false)
        inputBridge?.updateSession(null)
        audioOutput.stop()
        exitStreamMode()
        hostAdapter.submit(devices, selectedDeviceID, connectedAddrOrNull()) // 清已连接状态点
        if (finalStatus != null) {
            // 保持窗口 6s：断开/终断的可操作消息不被 3s 轮询瞬间冲掉（阶段3b R3 修复，fc10077 原样）。
            statusHoldUntilMs = android.os.SystemClock.uptimeMillis() + 6000L
            setStatusSticky(finalStatus)
        }
    }

    // MARK: - 设置（§3.4 壳变体：gear → 模态面板）

    private fun openSettings() {
        val s = session
        val info = if (s != null) {
            "${s.peerAddr()} · 会话 ${s.sessionIdHex()} · epoch ${s.epoch()}"
        } else {
            "-"
        }
        SettingsDialogFragment.newInstance(
            coreVersionCache ?: "-", info, lastAudioOn, overlayStatsVisible(),
            ThemeStore.get(this).id
        ).show(supportFragmentManager, TAG_SETTINGS_DIALOG)
    }

    override fun onAudioToggle(on: Boolean) {
        val s = session ?: return
        try {
            // 既有 API（bindings session.set_audio_enabled，client_start.rs 热切语义）——协议零改动。
            s.setAudioEnabled(on)
            lastAudioOn = on
        } catch (e: Throwable) {
            (supportFragmentManager.findFragmentByTag(TAG_SETTINGS_DIALOG) as? SettingsDialogFragment)
                ?.revertAudio(!on)
            setStatusSticky(
                if (e is HermitixFfiException) {
                    ErrorText.describe(e, "音频开关")
                } else {
                    "音频开关失败：${e.message}"
                })
        }
    }

    /** §3.2 v2：「显示统计」开关——持久化 + 热注入 overlay（流化中即时生效；纯呈现，无回滚）。 */
    override fun onStatsToggle(on: Boolean) {
        prefs.edit().putBoolean(KEY_OVERLAY_STATS, on).apply()
        overlay.statsEnabled = on
    }

    /** §1.2 v3：主题行三态切换——持久化 + recreate 生效（attachBaseContext 重跑 uiMode 覆写；
     *  流化中切换亦安全：onDestroy 走既有 teardown（stopMedia join），不遗留会话）。 */
    override fun onThemeChange(choice: ThemeChoice) {
        ThemeStore.set(this, choice)
        (supportFragmentManager.findFragmentByTag(TAG_SETTINGS_DIALOG) as? SettingsDialogFragment)
            ?.dismissAllowingStateLoss()
        recreate()
    }

    // MARK: - P10 overlay 统计采样（1Hz，纯呈现）

    private fun startStatsTicker() {
        stopStatsTicker()
        val r = object : Runnable {
            override fun run() {
                if (isShuttingDown || session == null) return
                videoRenderer?.let { vr -> overlay.tickStats(vr.displayedFrames(), vr.displayedBytesTotal()) }
                uiHandler.postDelayed(this, STATS_TICK_MS)
            }
        }
        statsRunnable = r
        uiHandler.postDelayed(r, STATS_TICK_MS)
    }

    private fun stopStatsTicker() {
        statsRunnable?.let { uiHandler.removeCallbacks(it) }
        statsRunnable = null
    }

    // MARK: - 错误提示

    /** 输入发送失败：2s 限速 + Protocol 变体 v2 门提示（组合键/触摸需协议 v2）。 */
    private fun reportSendError(e: HermitixFfiException) {
        val now = android.os.SystemClock.uptimeMillis()
        if (lastSendErrorAt != 0L && now - lastSendErrorAt < 2000L) {
            return
        }
        lastSendErrorAt = now
        var text = "输入发送失败（0x${ErrorText.hex(ErrorText.codeForDisplay(e))}）"
        if (e is HermitixFfiException.Protocol) {
            text += "——组合键/触摸需协议 v2，对端可能版本过低；可先只用无修饰按键与鼠标"
        }
        setStatusSticky(text)
    }

    /** 主线程专用：写状态（普通消息 = 3.5s 自隐 + 同文案去重，§3.5/D8）。 */
    private fun setStatus(text: String) {
        if (isShuttingDown) return
        pill.show(text, PILL_AUTO_HIDE_MS)
    }

    /** 错误/会话类消息：驻留（「错误可驻留到下次操作」，§3.5），至下一条状态替换或用户动作清除。 */
    private fun setStatusSticky(text: String) {
        if (isShuttingDown) return
        pill.show(text, 0L)
    }

    /** 轮询/刷新专用状态写入：保持窗口内让路（会话事件文案不被冲掉；fc10077 原样——改写为写 pill）。 */
    private fun pollSetStatus(text: String) {
        if (android.os.SystemClock.uptimeMillis() < statusHoldUntilMs) return
        setStatus(text)
    }

    // MARK: - 生命周期

    /** v0.17.3 平板/投影仪适配：旋转/窗口尺寸变化（configChanges 已声明 = 不重建）→ 重算网格 span。
      *  规则集中 AdaptiveLayout：主机磁贴按屏宽分桶（手机 <600dp → 2 列 = 基线不变）。 */
    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        AdaptiveLayout.applyHostGrid(deviceGrid)
        AdaptiveLayout.applyAppGrid(appGrid)
    }

    override fun onDestroy() {
        isShuttingDown = true
        stopPolling()
        stopStatsTicker()
        overlay.stop()
        inputBridge?.setEnabled(false)
        inputBridge?.updateSession(null)
        session?.let { s ->
            // stopMedia join 三线程：主线程同步执行（通常毫秒级；极端看门狗 12s）。
            try {
                s.stopMedia()
            } catch (e: Throwable) {
                Log.w(TAG, "stopMedia failed on destroy", e)
            }
            session = null
        }
        mediaSink = null
        audioOutput.stop()
        videoRenderer?.shutdown()
        super.onDestroy()
    }

    companion object {
        private const val TAG = "HermitixShell"
        private const val TAG_PAIR_DIALOG = "pair_dialog"
        private const val TAG_SETTINGS_DIALOG = "settings_dialog"
        private const val POLL_INTERVAL_MS = 3000L
        private const val LIST_HOSTS_TIMEOUT_MS = 1500uL // listHosts 参数 = ULong
        private const val EMPTY_LIST_TEXT = "（暂无设备：点「立即刷新」扫描局域网）"

        /** §3.5/D8：普通消息自隐 3.5s（规范 3-4s）；错误类 = 0 驻留。 */
        private const val PILL_AUTO_HIDE_MS = 3500L

        /** ②e 降级路径驻留文案（契约第 4 条原文，勿改字面量）。 */
        private const val DEGRADED_PILL_TEXT = "应用目录不可用，已直接串流桌面"

        /** ②e 目录查询进行中占位文案。 */
        private const val APP_GRID_LOADING_TEXT = "正在查询应用目录…" 

        /** P10 overlay 统计采样周期（1Hz）。 */
        private const val STATS_TICK_MS = 1000L

        /** §3.2 v2：壳设置持久化（SharedPreferences 默认文件；统计开关 = 布尔，默认关）。
         *  internal：ThemeStore（主题行持久化，§1.2 v3）同源共用本文件名。 */
        internal const val PREFS_NAME = "twin_shell"
        private const val KEY_OVERLAY_STATS = "overlay_stats_visible"
    }
}
