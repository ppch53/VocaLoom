package com.openless.app

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.ColorStateList
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Rect
import android.graphics.Typeface
import android.graphics.drawable.RippleDrawable
import android.inputmethodservice.InputMethodService
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import android.text.InputType
import android.util.Log
import android.view.Gravity
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.LinearLayout.LayoutParams
import android.widget.TextView
import org.json.JSONObject
import java.lang.ref.WeakReference
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.abs

/** The Android voice panel owns one editor session and writes into its InputConnection. */
class OpenLessImeService : InputMethodService(), OpenLessOverlayBridge.OverlayStateListener {
    private enum class Phase { Idle, Recording, Processing }

    private val handler = Handler(Looper.getMainLooper())
    private val prefs by lazy { getSharedPreferences(PREFS, MODE_PRIVATE) }
    private var phase = Phase.Idle
    private var requestId = 0L
    private var sessionId: String? = null
    private var pendingStop = false
    private var message: String? = null
    private var backendReady = false
    private var lastHeartbeat = 0L
    private var activeEditorPackage: String? = null
    private var activeEditorFieldId = 0
    private var activeEditorInputType = 0
    private var panelFootprint: List<Int>? = null
    private var switchingKeyboard = false
    private var status: TextView? = null
    private var brand: View? = null
    private var linkDot: View? = null
    private var mic: VoiceKey? = null
    private var cancel: View? = null
    private var editorAction: TextView? = null

    private val autoStart = Runnable {
        val editor = currentInputEditorInfo
        if (isInputViewShown && phase == Phase.Idle && editor != null &&
            !ImePrivacyPolicy.isSensitivePackage(editor.packageName) &&
            VocaLoomSwitchBridge.isAutoRecordOnSwitchEnabled(this)
        ) startDictation()
    }
    private val heartbeat = object : Runnable {
        override fun run() {
            refreshBackend()
            if (!backendReady) OpenLessBackendWarmupActivity.ensureBackendReady(this@OpenLessImeService)
            handler.postDelayed(this, 6_000L)
        }
    }
    private val dictationWatchdog = Runnable {
        if (phase == Phase.Recording || phase == Phase.Processing) {
            Log.w(TAG, "dictation watchdog fired phase=$phase requestId=$requestId")
            failDictation()
        }
    }
    private val deferredInputViewCancel = Runnable {
        if (phase != Phase.Idle) {
            Log.i(TAG, "input view stayed hidden; cancelling dictation")
            cancelImeSession()
        }
    }

    override fun onCreate() {
        super.onCreate()
        ImeLearningPolicy.migrate(this)
        activeInstance = WeakReference(this)
        OpenLessOverlayBridge.imeListener = this
        OpenLessOverlayBridge.imeSessionListener = ::onImeSessionEvent
        OpenLessRuntimeService.imeRequested = true
        runCatching { startForegroundService(Intent(this, OpenLessRuntimeService::class.java)) }
            .onFailure { Log.w(TAG, "Unable to start the IME runtime service", it) }
        OpenLessBackendWarmupActivity.ensureBackendReady(this)
        handler.post(heartbeat)
    }

    override fun onDestroy() {
        cancelImeSession()
        handler.removeCallbacksAndMessages(null)
        if (activeInstance?.get() === this) {
            activeInstance = null
            stopRuntimeService()
            getSharedPreferences("openless_runtime", MODE_PRIVATE).edit().putBoolean("session_alive", false).apply()
        }
        if (OpenLessOverlayBridge.imeListener === this) {
            OpenLessOverlayBridge.imeListener = null
            OpenLessOverlayBridge.imeSessionListener = null
        }
        super.onDestroy()
    }

    private fun stopRuntimeService() {
        OpenLessRuntimeService.imeRequested = false
        if (OpenLessRuntimeService.authorizationActive()) return
        stopService(Intent(this, OpenLessRuntimeService::class.java))
    }

    override fun onEvaluateFullscreenMode(): Boolean = false

    override fun onStartInput(attribute: EditorInfo?, restarting: Boolean) {
        handler.removeCallbacks(deferredInputViewCancel)
        if (!(restarting && dictationActive() && sameEditor(attribute))) {
            cancelImeSession()
        }
        rememberEditor(attribute)
        switchingKeyboard = false
        super.onStartInput(attribute, restarting)
    }

    override fun onStartInputView(info: EditorInfo?, restarting: Boolean) {
        super.onStartInputView(info, restarting)
        handler.removeCallbacks(deferredInputViewCancel)
        rememberEditor(info)
        if (panelFootprint != footprint()) setInputView(onCreateInputView())
        refreshBackend()
        render()
        if (isPassword(info)) {
            VocaLoomSwitchBridge.clearAutoRecordArm()
            if (!switchingKeyboard) switchToTypingKeyboard()
            return
        }
        if (VocaLoomSwitchBridge.consumeAutoRecordArm() && phase == Phase.Idle &&
            acceptsDictation(info) && !ImePrivacyPolicy.isSensitivePackage(info?.packageName) &&
            VocaLoomSwitchBridge.isAutoRecordOnSwitchEnabled(this)
        ) handler.postDelayed(autoStart, 60L)
    }

    override fun onFinishInputView(finishingInput: Boolean) {
        // OEM redraws often hide and immediately restore the same input view.
        // Keep an active session briefly; a real field finish still arrives
        // through onFinishInput() / a non-restarting onStartInput().
        if (dictationActive() && !finishingInput) {
            handler.removeCallbacks(deferredInputViewCancel)
            handler.postDelayed(deferredInputViewCancel, INPUT_VIEW_RESTART_GRACE_MS)
        } else if (!dictationActive()) {
            cancelImeSession()
        }
        super.onFinishInputView(finishingInput)
    }

    override fun onFinishInput() {
        handler.removeCallbacks(deferredInputViewCancel)
        cancelImeSession()
        super.onFinishInput()
    }

    private fun dictationActive(): Boolean =
        phase == Phase.Recording || phase == Phase.Processing

    private fun rememberEditor(editor: EditorInfo?) {
        activeEditorPackage = editor?.packageName
        activeEditorFieldId = editor?.fieldId ?: 0
        activeEditorInputType = editor?.inputType ?: 0
    }

    private fun sameEditor(editor: EditorInfo?): Boolean =
        editor != null &&
            editor.packageName == activeEditorPackage &&
            editor.fieldId == activeEditorFieldId &&
            editor.inputType == activeEditorInputType

    private fun isPassword(editor: EditorInfo?): Boolean =
        editor != null && ImeLearningPolicy.isPassword(editor.inputType)

    private fun acceptsDictation(editor: EditorInfo?): Boolean =
        editor != null && editor.inputType != InputType.TYPE_NULL && !isPassword(editor)

    private fun refreshBackend() {
        backendReady = runCatching {
            OpenLessNative.requireBackendContract()
            OpenLessNative.nativeHasRegisteredActivityContext()
        }.getOrDefault(false)
        lastHeartbeat = SystemClock.elapsedRealtime()
        val color = if (backendReady) voiceTone(0xff008668, 0xff66d9b4) else voiceTone(0xffad641e, 0xffffbf77)
        linkDot?.background = voiceShape(color, 4)
        brand?.contentDescription = if (backendReady) voiceUi("VocaLoom，引擎已就绪", "VocaLoom, engine ready")
            else voiceUi("VocaLoom，引擎连接中", "VocaLoom, connecting to engine")
    }

    private fun startDictation() {
        if (phase != Phase.Idle || !isInputViewShown || !acceptsDictation(currentInputEditorInfo)) return
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            setPhase(Phase.Idle, voiceUi("请授予麦克风权限", "Allow microphone access"))
            launch(Intent(this, MicrophonePermissionActivity::class.java))
            return
        }
        refreshBackend()
        if (!backendReady) {
            OpenLessBackendWarmupActivity.ensureBackendReady(this)
            setPhase(Phase.Idle, voiceUi("引擎正在启动，请稍后重试", "Engine starting. Try again shortly."))
            return
        }
        haptic()
        requestId = nextRequestId.incrementAndGet()
        pendingStop = false
        setPhase(Phase.Recording)
        armDictationWatchdog(RECORDING_WATCHDOG_MS)
        if (!sendImeCommand("start", captureCursorContext())) failDictation()
    }

    /** Read the two caret slices once, with the editor privacy policy applied to both. */
    private fun captureCursorContext(): AndroidCursorContext? {
        if (!OpenLessAndroidPreferences.cursorContextEnabled(this)) return null
        val editor = currentInputEditorInfo ?: return null
        val connection = currentInputConnection ?: return null
        return ImePrivacyPolicy.captureCursorContext(
            enabled = true,
            inputType = editor.inputType,
            imeOptions = editor.imeOptions,
            packageName = editor.packageName,
            readBefore = { connection.getTextBeforeCursor(it, 0) },
            readAfter = { connection.getTextAfterCursor(it, 0) },
        )
    }

    private fun readCachedWindowContext(fallbackPackage: String?): ScreenContextCache.Snapshot? {
        if (!OpenLessAndroidPreferences.cursorContextEnabled(this)) return null
        val editor = currentInputEditorInfo ?: return null
        val editorPackage = editor.packageName?.takeIf { it.isNotBlank() } ?: return null
        val pkg = fallbackPackage?.takeIf { it.isNotBlank() } ?: editorPackage
        if (pkg != editorPackage || !ImePrivacyPolicy.allowsCursorContext(editor.inputType, editor.imeOptions, pkg)) {
            return null
        }
        return runCatching {
            ScreenContextCache.readValidSnapshot(noBackupFilesDir, pkg, System.currentTimeMillis())
        }.getOrNull()
    }

    private fun addLearningWindowMetadata(command: JSONObject) {
        if (!OpenLessAndroidPreferences.vocabularyLearningEnabled(this)) return
        val editor = currentInputEditorInfo ?: return
        val pkg = editor.packageName?.takeIf { it.isNotBlank() && it != packageName } ?: return
        if (!ImePrivacyPolicy.allowsCursorContext(editor.inputType, editor.imeOptions, pkg)) return
        if (!command.has("frontApp")) command.put("frontApp", pkg)
        if (!command.has("windowIdentity")) {
            runCatching { ScreenContextCache.readWindowIdentity(noBackupFilesDir, pkg) }
                .getOrNull()?.let { command.put("windowIdentity", it) }
        }
    }

    private fun sendImeCommand(action: String, cursorContext: AndroidCursorContext? = null): Boolean =
        runCatching {
            val command = JSONObject().apply {
                put("action", action)
                put("requestId", requestId)
                sessionId?.let { put("sessionId", it) }
                if (action == "start" && cursorContext != null) {
                    cursorContext.packageName?.let { put("frontApp", it) }
                    put("cursorBefore", cursorContext.before)
                    put("cursorAfter", cursorContext.after)
                }
                if (action == "start") {
                    val windowContext = readCachedWindowContext(cursorContext?.packageName)
                    if (windowContext != null) {
                        if (!has("frontApp")) put("frontApp", windowContext.packageName)
                        put("windowVisible", windowContext.text)
                        if (windowContext.windowIdentity.isNotBlank()) {
                            put("windowIdentity", windowContext.windowIdentity)
                        }
                    }
                    addLearningWindowMetadata(this)
                }
            }
            JSONObject(OpenLessNative.nativeImeCommand(command.toString())).optBoolean("ok")
        }.getOrDefault(false)

    private fun stopDictation() {
        if (phase != Phase.Recording) return
        haptic()
        pendingStop = true
        setPhase(Phase.Processing)
        armDictationWatchdog(PROCESSING_WATCHDOG_MS)
        // A quick tap can stop before Core has acknowledged the session ID.
        if (sessionId != null) {
            pendingStop = false
            if (!sendImeCommand("stop")) failDictation()
        }
    }

    private fun cancelImeSession() {
        handler.removeCallbacks(autoStart)
        handler.removeCallbacks(dictationWatchdog)
        handler.removeCallbacks(deferredInputViewCancel)
        if (requestId != 0L) sendImeCommand("cancel")
        requestId = 0L
        sessionId = null
        pendingStop = false
        setPhase(Phase.Idle)
    }

    private fun failDictation() {
        cancelImeSession()
        setPhase(Phase.Idle, voiceUi("听写失败，请重试", "Dictation failed. Try again."))
    }

    private fun armDictationWatchdog(timeoutMs: Long) {
        handler.removeCallbacks(dictationWatchdog)
        handler.postDelayed(dictationWatchdog, timeoutMs)
    }

    private fun onImeSessionEvent(json: String) {
        val event = runCatching { JSONObject(json) }.getOrNull() ?: return
        if (requestId == 0L || event.optLong("requestId") != requestId) return
        when (event.optString("kind")) {
            "started" -> {
                sessionId = event.optString("sessionId").takeIf { it.isNotBlank() }
                if (sessionId == null) {
                    failDictation()
                } else if (pendingStop || phase == Phase.Processing) {
                    pendingStop = false
                    if (!sendImeCommand("stop")) failDictation()
                }
            }
            "completed" -> {
                if (sessionId == null || event.optString("sessionId") != sessionId) return
                handler.removeCallbacks(dictationWatchdog)
                requestId = 0L
                sessionId = null
                pendingStop = false
                setPhase(Phase.Idle)
                commitImeText(event.optString("text"))
            }
            "error" -> failDictation()
        }
    }

    private fun commitImeText(text: String) {
        if (!isInputViewShown || !acceptsDictation(currentInputEditorInfo)) return
        val committed = text.isNotBlank() && runCatching {
            currentInputConnection?.commitText(text, 1) == true
        }.getOrDefault(false)
        if (!committed) setPhase(Phase.Idle, if (text.isBlank()) voiceUi("没有识别到文字", "No speech recognized")
            else voiceUi("无法写入当前输入框", "Could not insert into the current field"))
    }

    override fun onCapsuleStateChanged(state: String, message: String?, level: Float) {
        if (requestId == 0L) return
        when (state) {
            "recording" -> if (phase == Phase.Recording) mic?.level = if (level.isFinite()) level.coerceIn(0f, 1f) else 0f
            "transcribing", "polishing" -> if (phase == Phase.Recording) {
                setPhase(Phase.Processing)
                armDictationWatchdog(PROCESSING_WATCHDOG_MS)
            }
        }
    }

    private fun setPhase(next: Phase, statusMessage: String? = null) {
        phase = next
        message = statusMessage
        render()
    }

    private fun render() {
        val canSpeak = acceptsDictation(currentInputEditorInfo)
        status?.text = when (phase) {
            Phase.Recording -> voiceUi("聆听中…", "Listening…")
            Phase.Processing -> voiceUi("云端润色中…", "Polishing…")
            Phase.Idle -> message ?: if (canSpeak) voiceUi("点击说话 · 左右滑切键盘", "Tap to speak · Swipe to switch keyboards")
                else voiceUi("请使用打字键盘", "Use a typing keyboard")
        }
        mic?.apply {
            update(phase)
            isEnabled = canSpeak && phase != Phase.Processing
            alpha = if (!canSpeak) 0.48f else 1f
            contentDescription = when (phase) {
                Phase.Idle -> voiceUi("开始听写", "Start dictation")
                Phase.Recording -> voiceUi("停止听写", "Stop dictation")
                Phase.Processing -> voiceUi("云端润色中", "Polishing")
            }
        }
        cancel?.visibility = if (phase == Phase.Recording) View.VISIBLE else View.INVISIBLE
        editorAction?.text = when (imeAction()) {
            EditorInfo.IME_ACTION_SEND -> voiceUi("发送", "Send")
            EditorInfo.IME_ACTION_SEARCH -> voiceUi("搜索", "Search")
            EditorInfo.IME_ACTION_GO -> voiceUi("前往", "Go")
            EditorInfo.IME_ACTION_DONE -> voiceUi("完成", "Done")
            else -> voiceUi("换行", "Return")
        }
    }

    private fun imeAction(): Int {
        val options = currentInputEditorInfo?.imeOptions ?: return EditorInfo.IME_ACTION_NONE
        if (options and EditorInfo.IME_FLAG_NO_ENTER_ACTION != 0) return EditorInfo.IME_ACTION_NONE
        return when (val action = options and EditorInfo.IME_MASK_ACTION) {
            EditorInfo.IME_ACTION_SEND, EditorInfo.IME_ACTION_SEARCH,
            EditorInfo.IME_ACTION_GO, EditorInfo.IME_ACTION_DONE -> action
            else -> EditorInfo.IME_ACTION_NONE
        }
    }

    private fun performEditorAction() {
        haptic()
        val action = imeAction()
        if (action == EditorInfo.IME_ACTION_NONE) sendDownUpKeyEvents(KeyEvent.KEYCODE_ENTER)
        else currentInputConnection?.performEditorAction(action)
    }

    private fun deleteBackward() {
        val connection = currentInputConnection ?: return
        haptic()
        if (!connection.getSelectedText(0).isNullOrEmpty()) connection.commitText("", 1)
        else if (!connection.deleteSurroundingTextInCodePoints(1, 0)) connection.deleteSurroundingText(1, 0)
    }

    private fun deleteKey(): TextView = key("⌫", voiceUi("退格", "Delete"), ::deleteBackward).apply {
        val repeat = object : Runnable {
            override fun run() {
                if (!isPressed || !isAttachedToWindow) return
                deleteBackward()
                postDelayed(this, 65L)
            }
        }
        setOnLongClickListener { repeat.run(); true }
        setOnTouchListener { _, event ->
            if (event.actionMasked == MotionEvent.ACTION_UP || event.actionMasked == MotionEvent.ACTION_CANCEL) {
                removeCallbacks(repeat)
            }
            false
        }
    }

    @Suppress("DEPRECATION")
    private fun switchToTypingKeyboard() {
        if (switchingKeyboard) return
        switchingKeyboard = true
        VocaLoomSwitchBridge.clearAutoRecordArm()
        cancelImeSession()
        haptic()
        val manager = getSystemService(InputMethodManager::class.java)
        val token = window?.window?.attributes?.token
        val switched = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            runCatching { switchToPreviousInputMethod() }.getOrDefault(false) ||
                runCatching { switchToNextInputMethod(false) }.getOrDefault(false)
        } else token != null && manager != null && (
            runCatching { manager.switchToLastInputMethod(token) }.getOrDefault(false) ||
                runCatching { manager.switchToNextInputMethod(token, false) }.getOrDefault(false)
            )
        if (!switched) {
            switchingKeyboard = false
            manager?.showInputMethodPicker()
        }
    }

    private fun launch(intent: Intent) {
        runCatching { startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
            .onFailure { Log.w(TAG, "Unable to open IME activity", it) }
    }

    private fun haptic() {
        if (!prefs.getBoolean("key_haptic_enabled", true)) return
        @Suppress("DEPRECATION")
        val vibrator = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S)
            getSystemService(VibratorManager::class.java)?.defaultVibrator else getSystemService(Vibrator::class.java)
        val duration = prefs.getLong("key_haptic_duration_ms", 12L).coerceIn(1L, 500L)
        val amplitude = prefs.getInt("key_haptic_amplitude", 55).coerceIn(1, 255)
        runCatching { vibrator?.vibrate(VibrationEffect.createOneShot(duration, amplitude)) }
    }

    private fun footprint(): List<Int> =
        listOf(panelHeightDp(this), raiseHeightDp(this), resources.configuration.uiMode)

    override fun onCreateInputView(): View {
        panelFootprint = footprint()
        val content = SwipePanel().apply {
            orientation = LinearLayout.VERTICAL
            setPadding(voiceDp(16), voiceDp(10), voiceDp(16), voiceDp(12))
            setBackgroundColor(voiceTone(0xffeff1f7, 0xff151823))
            addView(buildTopBar(), LayoutParams(MATCH, voiceDp(48)))
            addView(buildVoiceControls(), LayoutParams(MATCH, 0, 1f))
            addView(buildBottomBar(), LayoutParams(MATCH, voiceDp(52)))
        }
        excludeFromSystemGestures(content)
        val raise = voiceDp(raiseHeightDp(this))
        val bottomSpace = View(this)
        val seededInset = voiceNavigationBottom(window?.window?.decorView?.rootWindowInsets)
        return LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(voiceTone(0xffeff1f7, 0xff151823))
            addView(content, LayoutParams(MATCH, voiceDp(panelHeightDp(this@OpenLessImeService))))
            addView(bottomSpace, LayoutParams(MATCH, raise + seededInset))
            setOnApplyWindowInsetsListener { _, insets ->
                val height = raise + voiceNavigationBottom(insets)
                if (bottomSpace.layoutParams.height != height) bottomSpace.layoutParams = LayoutParams(MATCH, height)
                insets
            }
        }
    }

    private fun buildTopBar(): View = row().apply {
        val brandRow = row().apply {
            setOnClickListener {
                requestHideSelf(0)
                OpenLessBackendWarmupActivity.openSettings(this@OpenLessImeService)
            }
            setOnLongClickListener {
                requestHideSelf(0)
                launch(Intent(this@OpenLessImeService, OpenLessKeyboardSettingsActivity::class.java))
                true
            }
            addView(BrandMark(), LayoutParams(voiceDp(28), voiceDp(24)))
            addView(label("VocaLoom", 17f, voiceInk).apply { setTypeface(typeface, Typeface.BOLD) },
                LayoutParams(WRAP, MATCH).apply { marginStart = voiceDp(8) })
            linkDot = View(context).also {
                addView(it, LayoutParams(voiceDp(8), voiceDp(8)).apply { marginStart = voiceDp(8) })
            }
        }
        brand = brandRow
        addView(brandRow, LayoutParams(0, MATCH, 1f))
        addView(row().apply {
            background = voiceShape(voiceTone(0xffe0e4f0, 0xff292f40), 22)
            setPadding(voiceDp(3), voiceDp(3), voiceDp(3), voiceDp(3))
            addView(FrameLayout(context).apply {
                background = voiceShape(tile, 18)
                isSelected = true
                contentDescription = voiceUi("当前为语音键盘", "Voice keyboard selected")
                addView(BrandMark(), FrameLayout.LayoutParams(voiceDp(20), voiceDp(18), Gravity.CENTER))
            }, LayoutParams(voiceDp(48), MATCH))
            addView(key(voiceUi("键盘", "Keyboard"), voiceUi("切换到打字键盘", "Switch to typing keyboard"),
                ::switchToTypingKeyboard).apply {
                textSize = 13f
                minWidth = voiceDp(56)
                setPadding(voiceDp(12), 0, voiceDp(12), 0)
                background = touchBackground(Color.TRANSPARENT, 18)
            }, LayoutParams(WRAP, MATCH))
        }, LayoutParams(WRAP, voiceDp(48)))
    }

    private fun buildVoiceControls(): View = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        gravity = Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL
        addView(View(this@OpenLessImeService), LayoutParams(MATCH, 0, 1f))
        addView(label("", 13.5f, voiceMuted).apply {
            minHeight = voiceDp(28)
            maxLines = 1
            ellipsize = android.text.TextUtils.TruncateAt.END
        }.also { status = it }, LayoutParams(MATCH, WRAP).apply { bottomMargin = voiceDp(10) })
        addView(row().apply {
            gravity = Gravity.CENTER
            addView(key("✕", voiceUi("取消录音", "Cancel recording")) { haptic(); cancelImeSession() }
                .also { cancel = it }, LayoutParams(voiceDp(48), voiceDp(48)))
            addView(FrameLayout(context).apply {
                mic = VoiceKey().apply {
                    setOnClickListener {
                        handler.removeCallbacks(autoStart)
                        if (phase == Phase.Recording) stopDictation() else startDictation()
                    }
                }.also { addView(it, FrameLayout.LayoutParams(WRAP, MATCH, Gravity.CENTER)) }
            }, LayoutParams(0, voiceDp(68), 1f).apply { marginStart = voiceDp(12); marginEnd = voiceDp(12) })
            addView(deleteKey(), LayoutParams(voiceDp(48), voiceDp(48)))
        }, LayoutParams(MATCH, voiceDp(68)).apply { bottomMargin = voiceDp(8) })
    }

    private fun buildBottomBar(): View = row().apply {
        addView(key("✎", voiceUi("切换润色风格", "Change polish style")) {
            haptic()
            runCatching { OpenLessNative.nativeSwitchStylePack() }
        }, LayoutParams(voiceDp(48), MATCH))
        addView(key("", null, ::performEditorAction).apply {
            textSize = 16f
            setTypeface(typeface, Typeface.BOLD)
            background = touchBackground(voiceTone(0xffffffff, 0xff30384d), 22)
        }.also { editorAction = it }, LayoutParams(0, MATCH, 1f).apply { marginStart = voiceDp(10); marginEnd = voiceDp(10) })
        addView(key("🌐", voiceUi("切换键盘", "Switch keyboard"), ::switchToTypingKeyboard), LayoutParams(voiceDp(48), MATCH))
    }

    private fun row() = LinearLayout(this).apply { gravity = Gravity.CENTER_VERTICAL }

    private fun label(value: String, size: Float, color: Int) = voiceLabel(value, size, color).apply {
        gravity = Gravity.CENTER
        includeFontPadding = false
    }
    private fun key(value: String, description: String?, action: () -> Unit) = label(value, 20f, voiceInk).apply {
        background = touchBackground(tile, 22)
        contentDescription = description
        minHeight = voiceDp(48)
        minWidth = voiceDp(48)
        setOnClickListener { action() }
    }

    private fun touchBackground(color: Int, radius: Int) =
        RippleDrawable(ColorStateList.valueOf(voiceTone(0x18141a31, 0x28ebf2ff)), voiceShape(color, radius), voiceShape(Color.WHITE, radius))

    private val tile get() = voiceTone(0xfff9faff, 0xff242c3d)

    private inner class SwipePanel : LinearLayout(this@OpenLessImeService) {
        private val slop = ViewConfiguration.get(context).scaledTouchSlop
        private var startX = 0f
        private var startY = 0f
        private var singlePointer = false

        private fun horizontal(event: MotionEvent, threshold: Int): Boolean =
            singlePointer && abs(event.x - startX) >= threshold && abs(event.x - startX) > abs(event.y - startY)

        override fun onInterceptTouchEvent(event: MotionEvent): Boolean {
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    startX = event.x
                    startY = event.y
                    singlePointer = true
                }
                MotionEvent.ACTION_POINTER_DOWN, MotionEvent.ACTION_CANCEL -> singlePointer = false
                MotionEvent.ACTION_MOVE -> if (horizontal(event, slop)) return true
            }
            return false
        }

        override fun onTouchEvent(event: MotionEvent): Boolean {
            when (event.actionMasked) {
                MotionEvent.ACTION_UP -> {
                    if (horizontal(event, voiceDp(72))) switchToTypingKeyboard()
                    singlePointer = false
                }
                MotionEvent.ACTION_POINTER_DOWN, MotionEvent.ACTION_CANCEL -> singlePointer = false
            }
            return true
        }
    }

    private inner class BrandMark : View(this@OpenLessImeService) {
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
        override fun onDraw(canvas: Canvas) {
            val heights = floatArrayOf(0.32f, 0.62f, 0.92f, 0.72f, 0.42f)
            val step = width / heights.size.toFloat()
            paint.color = voiceAccent
            for (index in heights.indices) {
                val x = (index + 0.15f) * step
                val top = height * (1f - heights[index]) / 2f
                canvas.drawRoundRect(x, top, x + step * 0.60f, height - top, step * 0.15f, step * 0.15f, paint)
            }
        }
    }

    private inner class VoiceKey : View(this@OpenLessImeService) {
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
        private var currentPhase: Phase? = null
        var level = 0f
            set(value) { field = value; invalidate() }

        override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
            setMeasuredDimension(resolveSize(voiceDp(176), widthMeasureSpec), resolveSize(voiceDp(68), heightMeasureSpec))
        }

        fun update(next: Phase) {
            if (currentPhase == next) return
            currentPhase = next
            level = 0f
            background = touchBackground(
                if (next == Phase.Recording) voiceTone(0xff087457, 0xff116f57) else voiceTone(0xff202c48, 0xff394665), 32,
            )
        }

        override fun onDraw(canvas: Canvas) {
            val x = width / 2f
            val y = height / 2f
            paint.color = Color.WHITE
            paint.style = Paint.Style.FILL
            when (currentPhase) {
                Phase.Recording -> {
                    paint.strokeCap = Paint.Cap.ROUND
                    paint.strokeWidth = voiceDp(3).toFloat()
                    for (bar in -3..3) {
                        val halfHeight = voiceDp(17) * (0.16f + 0.84f * level) * (1f - abs(bar) * 0.16f)
                        val center = x + voiceDp(8) * bar
                        canvas.drawLine(center, y - halfHeight, center, y + halfHeight, paint)
                    }
                }
                Phase.Processing -> {
                    for (dot in -1..1) canvas.drawCircle(x + voiceDp(10) * dot, y, voiceDp(2).toFloat(), paint)
                }
                else -> {
                    val d = resources.displayMetrics.density
                    canvas.drawRoundRect(x - 5 * d, y - 13 * d, x + 5 * d, y + 4 * d, 5 * d, 5 * d, paint)
                    paint.style = Paint.Style.STROKE
                    paint.strokeWidth = 2 * d
                    paint.strokeCap = Paint.Cap.ROUND
                    canvas.drawArc(x - 10 * d, y - 11 * d, x + 10 * d, y + 9 * d, 0f, 180f, false, paint)
                    canvas.drawLine(x, y + 9 * d, x, y + 14 * d, paint)
                }
            }
        }
    }

    companion object {
        private const val TAG = "OpenLessImeService"
        private const val MATCH = ViewGroup.LayoutParams.MATCH_PARENT
        private const val WRAP = ViewGroup.LayoutParams.WRAP_CONTENT
        private const val RECORDING_WATCHDOG_MS = 180_000L
        private const val PROCESSING_WATCHDOG_MS = 45_000L
        private const val INPUT_VIEW_RESTART_GRACE_MS = 450L
        internal const val PREFS = "openless_ime_ui"
        const val PREF_KEYBOARD_HEIGHT_DP = "keyboard_height_dp"
        const val DEFAULT_KEYBOARD_HEIGHT_DP = 300
        const val MIN_KEYBOARD_HEIGHT_DP = 248
        const val MAX_KEYBOARD_HEIGHT_DP = 380
        const val PREF_KEYBOARD_RAISE_DP = "keyboard_raise_dp"
        const val DEFAULT_KEYBOARD_RAISE_DP = 0
        const val MIN_KEYBOARD_RAISE_DP = 0
        const val MAX_KEYBOARD_RAISE_DP = 80

        private val nextRequestId = AtomicLong()
        @Volatile private var activeInstance: WeakReference<OpenLessImeService>? = null

        fun panelHeightDp(context: Context): Int = context.getSharedPreferences(PREFS, MODE_PRIVATE)
            .getInt(PREF_KEYBOARD_HEIGHT_DP, DEFAULT_KEYBOARD_HEIGHT_DP).coerceIn(MIN_KEYBOARD_HEIGHT_DP, MAX_KEYBOARD_HEIGHT_DP)

        fun raiseHeightDp(context: Context): Int = context.getSharedPreferences(PREFS, MODE_PRIVATE)
            .getInt(PREF_KEYBOARD_RAISE_DP, DEFAULT_KEYBOARD_RAISE_DP).coerceIn(MIN_KEYBOARD_RAISE_DP, MAX_KEYBOARD_RAISE_DP)

        fun isInputPanelCurrentlyShown(): Boolean = activeInstance?.get()?.isInputViewShown == true

        fun backendDebugSnapshot(): String {
            val ime = activeInstance?.get() ?: return "ime=none heartbeat=none"
            val ageMs = if (ime.lastHeartbeat == 0L) -1 else SystemClock.elapsedRealtime() - ime.lastHeartbeat
            val backend = if (ime.backendReady) "ready" else "not-ready"
            return "ime=present backend=$backend ageMs=$ageMs phase=${ime.phase.name.lowercase()}"
        }

        fun requestInputPanelAfterWarmup(delayMs: Long = 260L) {
            val ime = activeInstance?.get() ?: return
            ime.handler.postDelayed({
                if (activeInstance?.get() === ime && ime.acceptsDictation(ime.currentInputEditorInfo)) {
                    ime.requestShowSelf(InputMethodManager.SHOW_IMPLICIT)
                }
            }, delayMs)
        }

        private fun excludeFromSystemGestures(view: View) {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return
            view.addOnLayoutChangeListener { target, left, top, right, bottom, _, _, _, _ ->
                target.systemGestureExclusionRects = listOf(Rect(0, 0, right - left, bottom - top))
            }
        }
    }
}
