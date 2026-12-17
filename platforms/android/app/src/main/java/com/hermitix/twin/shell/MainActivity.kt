package com.hermitix.twin.shell

import android.app.Activity
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.view.KeyEvent
import android.widget.ArrayAdapter
import android.widget.Button
import android.widget.CheckBox
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.ListView
import android.widget.TextView
import uniffi.hermitix.DeviceEntry
import uniffi.hermitix.HermitixFfiException
import uniffi.hermitix.Session
import uniffi.hermitix.connect
import uniffi.hermitix.coreVersion
import uniffi.hermitix.listHosts

/**
 * Hermitix Twin — Android Kotlin 壳主控制器（P9）。
 *
 * 职责：单 Activity UI（设备列表/PIN/连接/断开/状态行/视频区）+ 连接生命周期
 * （connect → startMedia → 运行中回调 → stopMedia / onSessionLost）+ 错误话术分流。
 * 行为语义逐条对齐 platforms/macos/ShellController.swift（其又循鸿蒙 demo）：
 * 版本自检 → 发现（listHosts 1500ms + 3s 轮询）→ PIN 6 位校验 → 连接 → 会话信息。
 *
 * 线程纪律：本类全部状态与 UI 只在主线程读写；阻塞型 FFI（listHosts/connect，秒级）
 * 一律后台线程执行，结果 marshal 回主线程。
 */
class MainActivity : Activity() {

    // ---- FFI 会话状态（仅主线程读写）----
    private var session: Session? = null
    private var mediaSink: ShellMediaSink? = null
    private val devices = mutableListOf<DeviceEntry>()
    private var selectedDeviceID: String? = null
    private var isRefreshing = false
    private var isBusy = false
    private var isShuttingDown = false
    private var pollRunnable: Runnable? = null

    /** 输入发送失败提示的限速时间戳（ms）：高频事件不刷屏（同 macOS 2s 限速）。 */
    private var lastSendErrorAt = 0L

    /**
     * 轮询状态行保持窗口（ms，uptimeMillis 口径）：teardown（断开/会话终断）后设入，
     * 窗口内轮询/刷新的状态写入让路——保证「会话已断开（0x…）…」这类可操作消息至少
     * 可见数秒，不再被 3s 轮询的「未发现主机」瞬间冲掉（阶段3b R3 缺陷修复）。
     */
    private var statusHoldUntilMs = 0L

    // ---- 协作对象 ----
    private val audioOutput = AudioOutput()
    private var videoRenderer: VideoRenderer? = null
    private var inputBridge: InputBridge? = null
    private val uiHandler = Handler(Looper.getMainLooper())

    // ---- UI ----
    private lateinit var titleView: TextView
    private lateinit var refreshButton: Button
    private lateinit var autoRefreshCheck: CheckBox
    private lateinit var deviceList: ListView
    private lateinit var addrField: EditText
    private lateinit var pinField: EditText
    private lateinit var connectButton: Button
    private lateinit var disconnectButton: Button
    private lateinit var statusView: TextView
    private lateinit var videoArea: FrameLayout
    private lateinit var imageView: ImageView
    private lateinit var placeholderView: TextView

    // MARK: - 启动

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // JNA 库名覆盖：uniffi 0.29 生成代码默认找 "uniffi_hermitix" 库
        // （hermitix.kt:373-379，componentName="hermitix"），而本工程产物为
        // libhermitix_bindings.so（cargo crate 名）→ 首次触碰 FFI 前必须覆盖。
        System.setProperty("uniffi.component.hermitix.libraryOverride", "hermitix_bindings")
        setContentView(R.layout.activity_main)
        bindViews()
        wireControls()
        setupVideoArea()
        videoRenderer = VideoRenderer(imageView, placeholderView)
        inputBridge = InputBridge(
            videoView = { videoArea },
            onSendFailure = { e -> reportSendError(e) })
        // 版本自检（循鸿蒙 demo aboutToAppear / macOS 壳 start）：dylib 缺失、
        // JNA/jnidispatch 加载失败、契约/校验和失配都会在此暴露——捕获后仍展示 UI（便于排障）。
        try {
            val ver = coreVersion()
            titleView.text = "Hermitix Twin · core $ver"
            setStatus("core $ver——选择主机、输入 6 位配对码后点「连接」")
        } catch (e: Throwable) {
            titleView.text = "Hermitix Twin"
            setStatus("核心库加载失败：${e.message}")
            Log.e(TAG, "coreVersion failed", e)
        }
        autoRefreshCheck.isChecked = true
        startPolling()
        refreshDevices(manual = false)
    }

    private fun bindViews() {
        titleView = findViewById(R.id.title)
        refreshButton = findViewById(R.id.refresh)
        autoRefreshCheck = findViewById(R.id.autoRefresh)
        deviceList = findViewById(R.id.deviceList)
        addrField = findViewById(R.id.addr)
        pinField = findViewById(R.id.pin)
        connectButton = findViewById(R.id.connect)
        disconnectButton = findViewById(R.id.disconnect)
        statusView = findViewById(R.id.status)
        videoArea = findViewById(R.id.videoArea)
        imageView = findViewById(R.id.video)
        placeholderView = findViewById(R.id.videoPlaceholder)
    }

    private fun wireControls() {
        refreshButton.setOnClickListener { refreshDevices(manual = true) }
        autoRefreshCheck.setOnCheckedChangeListener { _, checked ->
            if (checked) startPolling() else stopPolling()
        }
        connectButton.setOnClickListener { connectClicked() }
        disconnectButton.setOnClickListener { disconnectClicked() }
        deviceList.setOnItemClickListener { _, _, position, _ -> deviceRowClicked(position) }
    }

    /// 视频区：黑底容器 + 接受焦点（连接后 requestFocus，避免按键焦点停留在 PIN 输入框）。
    private fun setupVideoArea() {
        videoArea.isFocusable = true
        videoArea.isFocusableInTouchMode = true
        videoArea.setOnKeyListener { _, keyCode, event ->
            // 返回键放行系统默认（断开/退出语义）；其余按键交 InputBridge。
            if (keyCode == KeyEvent.KEYCODE_BACK && event.action == KeyEvent.ACTION_DOWN) {
                return@setOnKeyListener false
            }
            val bridge = inputBridge ?: return@setOnKeyListener false
            if (event.action == KeyEvent.ACTION_DOWN) bridge.handleKeyDown(event) else bridge.handleKeyUp(event)
        }
        videoArea.setOnTouchListener { v, event ->
            inputBridge?.handleTouch(event, v) ?: false
        }
        videoArea.setOnGenericMotionListener { _, event ->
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
                        reloadDeviceList()
                        // 状态行留给会话事件（shell-statusline-fix）：已连接时轮询/刷新只更新
                        // 设备列表区——空结果的「未发现主机」不得冲掉已连接文案。未连接态行为不变。
                        if (session == null) {
                            pollSetStatus(
                                if (list.isEmpty()) {
                                    "未发现主机：确认对方已选择「我要投屏」"
                                } else {
                                    "发现 ${list.size} 台主机：点击列表行选中，输入配对码后「连接」"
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

    private fun reloadDeviceList() {
        val rows: List<String>
        if (devices.isEmpty()) {
            rows = listOf(EMPTY_LIST_TEXT)
        } else {
            rows = devices.map { d ->
                val mark = if (d.id == selectedDeviceID) "● " else "○ "
                "$mark${d.name} · ${d.addr}"
            }
        }
        deviceList.adapter = ArrayAdapter(this, android.R.layout.simple_list_item_1, rows)
    }

    private fun deviceRowClicked(position: Int) {
        if (devices.isEmpty()) return
        val d = devices.getOrNull(position) ?: return
        selectedDeviceID = d.id
        reloadDeviceList()
        setStatus("已选择 ${d.name}（${d.addr}）：输入 6 位配对码后点「连接」")
    }

    // MARK: - 连接生命周期

    private fun connectClicked() {
        if (isBusy || session != null) return
        // 手动地址优先（绕过 mDNS——模拟器 slirp 不过组播；真机 mDNS 失效场景同样需要）。
        val manualAddr = addrField.text.toString().trim()
        val targetAddr: String
        if (manualAddr.isNotEmpty()) {
            if (!manualAddr.matches(Regex("^[A-Za-z0-9_.\\-]+:\\d{1,5}$"))) {
                setStatus("手动地址格式应为 ip:port（如 10.0.2.2:48010）")
                return
            }
            targetAddr = manualAddr
        } else {
            val device = devices.firstOrNull { it.id == selectedDeviceID }
            if (device == null) {
                setStatus("请先在左侧列表点击选择一台主机（或填手动地址）")
                return
            }
            targetAddr = device.addr
        }
        val pin = pinField.text.toString()
        if (pin.length != 6 || pin.any { !it.isDigit() }) {
            // 循鸿蒙 demo：6 位数字校验（无 PIN 模式需改此处，见 macOS 壳 README 同款说明）。
            setStatus("请输入主机界面展示的 6 位数字配对码")
            return
        }
        isBusy = true
        connectButton.isEnabled = false
        setStatus("正在连接 $targetAddr …")
        Thread {
            // connect = 同步握手（X25519 + PIN 校验往返；不可达约 3s 超时归 Network 域）。
            val result = runCatching { connect(targetAddr, pin) }
            uiHandler.post {
                if (isShuttingDown) return@post
                isBusy = false
                connectButton.isEnabled = true
                result.fold(
                    onSuccess = { s -> onConnected(s) },
                    onFailure = { e ->
                        // 连接失败（含 PinMismatch 0x1003）同属可操作消息：保持窗口防轮询瞬冲。
                        statusHoldUntilMs = android.os.SystemClock.uptimeMillis() + 6000L
                        setStatus(
                            if (e is HermitixFfiException) {
                                ErrorText.describe(e, "连接")
                            } else {
                                "连接失败：${e.message}"
                            })
                    })
            }
        }.start()
    }

    private fun onConnected(s: Session) {
        session = s
        disconnectButton.isEnabled = true
        val sink = ShellMediaSink(
            renderer = videoRenderer!!,
            audio = audioOutput,
            ui = uiHandler,
            statusHandler = { text -> setStatus(text) },
            lostHandler = { code, message -> handleSessionLost(code, message) })
        mediaSink = sink
        videoRenderer!!.reset()
        // 音频引擎先于 startMedia 启动：环形缓冲就绪后 Rust 音频线程才有落点（同 macOS 壳）。
        audioOutput.start()?.let { msg ->
            setStatus("音频引擎启动失败（仅视频）：$msg")
        }
        try {
            s.startMedia(sink, true)
        } catch (e: Throwable) {
            // 启动媒体失败：会话保留（可再 start），v1 简化为提示后由用户断开重连。
            setStatus(
                if (e is HermitixFfiException) {
                    ErrorText.describe(e, "启动媒体")
                } else {
                    "启动媒体失败：${e.message}"
                })
            inputBridge?.setEnabled(false)
            return
        }
        inputBridge?.updateSession(s)
        inputBridge?.setEnabled(true)
        pinField.isEnabled = false // 焦点离开输入框：连接后按键全部回传主机。
        videoArea.requestFocus()
        setStatus("已连接 ${s.peerAddr()} · 会话 ${s.sessionIdHex()} · epoch ${s.epoch()}——点击视频区即可回传键鼠")
    }

    private fun disconnectClicked() {
        if (session == null) {
            setStatus("当前没有会话")
            return
        }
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
        inputBridge?.setEnabled(false)
        inputBridge?.updateSession(null)
        audioOutput.stop()
        disconnectButton.isEnabled = false
        pinField.isEnabled = true
        if (finalStatus != null) {
            // 保持窗口 6s：断开/终断的可操作消息不被 3s 轮询瞬间冲掉（阶段3b R3 修复）。
            statusHoldUntilMs = android.os.SystemClock.uptimeMillis() + 6000L
            setStatus(finalStatus)
        }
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
        setStatus(text)
    }

    /** 主线程专用：更新状态行。 */
    private fun setStatus(text: String) {
        if (isShuttingDown) return
        statusView.text = text
    }

    /** 轮询/刷新专用状态写入：保持窗口内让路（会话事件文案不被冲掉）。 */
    private fun pollSetStatus(text: String) {
        if (android.os.SystemClock.uptimeMillis() < statusHoldUntilMs) return
        setStatus(text)
    }

    // MARK: - 生命周期

    override fun onDestroy() {
        isShuttingDown = true
        stopPolling()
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
        private const val POLL_INTERVAL_MS = 3000L
        private const val LIST_HOSTS_TIMEOUT_MS = 1500uL // listHosts 参数 = ULong
        private const val EMPTY_LIST_TEXT = "（暂无设备：点「立即刷新」扫描局域网）"
    }
}
