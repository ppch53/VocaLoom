package com.openless.app

import android.accessibilityservice.AccessibilityService
import android.app.KeyguardManager
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.res.Configuration
import android.database.ContentObserver
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.PixelFormat
import android.graphics.Rect
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.ResultReceiver
import android.os.SystemClock
import android.provider.Settings
import android.text.Spanned
import android.text.TextUtils
import android.util.Log
import android.view.Gravity
import android.view.View
import android.view.WindowInsets
import android.view.WindowManager
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo
import android.view.accessibility.AccessibilityWindowInfo
import android.widget.TextView
import android.widget.Toast
import androidx.annotation.Keep
import androidx.annotation.RequiresApi
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference

/** Detects IME windows for overlay keyboard trigger mode and performs paste insertion. */
class OpenLessAccessibilityService : AccessibilityService() {
    private val mainHandler = Handler(Looper.getMainLooper())
    private val keyboardRefreshRunnable = Runnable { updateKeyboardOverlayState() }
    private val candidateTileWindowManager by lazy { getSystemService(WINDOW_SERVICE) as WindowManager }
    private val candidateTileRefresh = Runnable { updateCandidateBarSwitchTile(findInputMethodBounds()) }
    private val defaultImeObserver = object : ContentObserver(mainHandler) {
        override fun onChange(selfChange: Boolean) {
            updateCandidateBarSwitchTile(findInputMethodBounds())
        }
    }
    private var observingDefaultIme = false
    private var candidateTileActive = false
    private var candidateTileEpoch = 0L
    private var candidateTile: CandidateBarWaveTileView? = null
    private var candidateTileEnabled = false
    private var candidateTileOffsetDp = 0
    private var lastCandidatePrefsRequest = -CANDIDATE_PREFS_REFRESH_MS
    private data class ScreenContextTarget(val packageName: String, val windowIdentity: String)
    private val screenContextKeyguard by lazy { getSystemService(KeyguardManager::class.java) }
    private var screenContextTarget: ScreenContextTarget? = null
    private var lastScreenContextCapture = -ScreenContextCache.COLLECT_MIN_INTERVAL_MS
    private var screenContextCaptureScheduled = false
    private val screenContextCapture = Runnable {
        screenContextCaptureScheduled = false
        captureScreenContext()
    }
    private val screenContextExpiry = Runnable { discardScreenContextSnapshot() }
    private var lastEditableFocus: AccessibilityNodeInfo? = null
    private var selectionGeneration = 0L
    private var capturedSelection: OpenLessAccessibilitySelection? = null
    private var capturedSelectionNode: AccessibilityNodeInfo? = null
    private var vocabularyGeneration = 0L
    private var vocabularyNode: AccessibilityNodeInfo? = null
    private var vocabularyPendingWindow: ScreenContextTarget? = null
    private var vocabularyWindow: ScreenContextTarget? = null
    private var vocabularyWindowGeneration = 0L
    private var learningWindowIdentity: ScreenContextTarget? = null
    private var vocabularyAnchorUntil = 0L
    private var vocabularyCard: android.view.View? = null
    private val badgeWindowManager by lazy { getSystemService(WINDOW_SERVICE) as WindowManager }
    private val badgePowerManager by lazy { getSystemService(PowerManager::class.java) }
    private var learnedBadge: TextView? = null
    private var badgeNotices: List<LearnedBadgePolicy.Notice> = emptyList()
    private var badgeRequest = 0L
    private var badgeInsetsProbe: View? = null
    private var legacyBadgeInsets: WindowInsets? = null
    private val badgeInsetsTimeout = Runnable { removeBadgeInsetsProbe() }
    private val badgeFade = Runnable {
        val view = learnedBadge ?: return@Runnable
        view.animate().alpha(0f).setDuration(LearnedBadgePolicy.FADE_MS).withEndAction {
            if (learnedBadge === view) hideLearnedBadge()
        }.start()
    }
    private val badgeVisibilityCheck = object : Runnable {
        override fun run() {
            if (learnedBadge == null) return
            if (learnedBadgePlacement() == null) hideLearnedBadge()
            else mainHandler.postDelayed(this, BADGE_VISIBILITY_INTERVAL_MS)
        }
    }
    private val vocabularyRead = Runnable { readVocabularyText(anchoring = false) }
    private val vocabularyAnchorRead = Runnable { readVocabularyText(anchoring = true) }
    private val vocabularyTimeout = Runnable { detachVocabularyNode() }
    private val vocabularyWindowRecheck = Runnable {
        val target = withScreenContextWindow { _, window, pkg ->
            ScreenContextTarget(pkg, window.id.toString())
        }
        updateLearningWindowIdentity(target)
        vocabularyForegroundChanged(target, blocked = target == null)
    }
    private var vocabularyCardTimeout: Runnable? = null
    @Volatile private var vocabularyEpoch = 0L

    private fun postVocabulary(action: () -> Unit) {
        val epoch = vocabularyEpoch
        mainHandler.post {
            if (instance === this && vocabularyEpoch == epoch) action()
        }
    }

    private fun invalidateVocabularyLifecycle() {
        vocabularyEpoch++
        badgeRequest++
        stopVocabularyObservation(closeWindow = true)
        updateLearningWindowIdentity(null)
        hideVocabularyCard()
        hideLearnedBadge()
        removeBadgeInsetsProbe()
    }

    private var vocabularyCardRequest = 0L

    private fun requestVocabulary(operation: String, data: Bundle = Bundle(), observation: Boolean = false, callback: (Boolean, Bundle?) -> Unit) {
        val epoch = vocabularyEpoch
        val generation = vocabularyGeneration
        OpenLessVocabularyIpc.request(this, operation, data) { ok, response ->
            if (instance === this && vocabularyEpoch == epoch && (!observation || vocabularyGeneration == generation)) {
                callback(ok, response)
            }
        }
    }

    private fun refreshVocabularyCard() {
        refreshLearnedBadge()
        val request = ++vocabularyCardRequest
        if (!OpenLessAndroidPreferences.overlayDisplayAllowed(this)) {
            hideVocabularyCard()
            return
        }
        requestVocabulary("pending") { ok, response ->
            if (request == vocabularyCardRequest) showVocabularyCard(if (ok) response?.getString("json") ?: "[]" else "[]")
        }
    }

    private fun refreshLearnedBadge() {
        val request = ++badgeRequest
        if (learnedBadgePlacement() == null) {
            hideLearnedBadge()
            return
        }
        requestVocabulary("pending_learned") { ok, response ->
            if (request != badgeRequest) return@requestVocabulary
            val json = if (ok) response?.getString("json").orEmpty() else ""
            updateLearnedBadge(LearnedBadgePolicy.select(json, System.currentTimeMillis()))
        }
    }

    private fun updateLearnedBadge(notices: List<LearnedBadgePolicy.Notice>) {
        if (notices.isEmpty()) {
            hideLearnedBadge()
            return
        }
        val placement = learnedBadgePlacement()
        if (placement == null) {
            hideLearnedBadge()
            return
        }
        val previous = learnedBadge
        val view = previous ?: TextView(this).apply {
            setSingleLine()
            ellipsize = TextUtils.TruncateAt.END
            textSize = 12f
            typeface = android.graphics.Typeface.DEFAULT_BOLD
            gravity = Gravity.CENTER_VERTICAL
            includeFontPadding = false
            setPadding(voiceDp(10), voiceDp(4), voiceDp(10), voiceDp(4))
            setOnClickListener { undoLearnedBadge() }
        }
        val hasNewNotice = notices.any { it !in badgeNotices }
        val terms = LearnedBadgePolicy.terms(notices)
        val zh = resources.configuration.locales[0]?.language == "zh"
        view.text = if (zh) "已学 $terms" else "Learned $terms"
        view.contentDescription = if (zh) "撤销学词 $terms" else "Undo learned words $terms"
        view.maxWidth = placement.maxWidth
        styleLearnedBadge(view)
        val params = WindowManager.LayoutParams(
            WindowManager.LayoutParams.WRAP_CONTENT,
            voiceDp(32),
            WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN or
                WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.START
            x = placement.x
            y = placement.y
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) setFitInsetsTypes(0)
            setTitle("VocaLoom learned vocabulary")
        }
        try {
            if (previous == null) {
                badgeWindowManager.addView(view, params)
                learnedBadge = view
            } else {
                val current = view.layoutParams as WindowManager.LayoutParams
                if (current.x != params.x || current.y != params.y || current.height != params.height) {
                    badgeWindowManager.updateViewLayout(view, params)
                }
            }
        } catch (_: RuntimeException) {
            hideLearnedBadge()
            return
        }
        badgeNotices = notices
        if (hasNewNotice) {
            view.animate().withEndAction(null).cancel()
            view.alpha = 1f
            view.isEnabled = true
            mainHandler.removeCallbacks(badgeFade)
            val remaining = notices.maxOf { it.expiresAtMs } - System.currentTimeMillis()
            val lifetime = minOf(LearnedBadgePolicy.DISPLAY_MS, remaining).coerceAtLeast(0L)
            mainHandler.postDelayed(badgeFade, (lifetime - LearnedBadgePolicy.FADE_MS).coerceAtLeast(0L))
        }
        mainHandler.removeCallbacks(badgeVisibilityCheck)
        mainHandler.postDelayed(badgeVisibilityCheck, BADGE_VISIBILITY_INTERVAL_MS)
    }

    private fun styleLearnedBadge(view: TextView) {
        val dark = resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK ==
            Configuration.UI_MODE_NIGHT_YES
        view.setTextColor(if (dark) 0xffe4f5eb.toInt() else 0xff214b36.toInt())
        view.background = GradientDrawable().apply {
            cornerRadius = voiceDp(16).toFloat()
            setColor(if (dark) 0xeb263d32.toInt() else 0xf0e4f4e9.toInt())
            setStroke(voiceDp(1), if (dark) 0xff547563.toInt() else 0xffb7d6c3.toInt())
        }
        val dot = GradientDrawable().apply {
            shape = GradientDrawable.OVAL
            setColor(if (dark) 0xff85e4ab.toInt() else 0xff288354.toInt())
            setBounds(0, 0, voiceDp(4), voiceDp(4))
        }
        view.setCompoundDrawablesRelative(dot, null, null, null)
        view.compoundDrawablePadding = voiceDp(4)
    }

    @Suppress("DEPRECATION")
    private fun learnedBadgePlacement(): LearnedBadgePolicy.Placement? {
        if (!OpenLessAndroidPreferences.vocabularyLearningEnabled(this) ||
            screenContextKeyguard?.isKeyguardLocked != false || badgePowerManager?.isInteractive != true
        ) return null
        return runCatching {
            val width: Int
            val statusHeight: Int
            val cutoutBounds: List<Rect>
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                val metrics = badgeWindowManager.currentWindowMetrics
                val insets = metrics.windowInsets
                if (!insets.isVisible(WindowInsets.Type.statusBars())) return null
                width = metrics.bounds.width()
                statusHeight = insets.getInsets(WindowInsets.Type.statusBars()).top
                cutoutBounds = insets.displayCutout?.boundingRects.orEmpty()
            } else {
                val display = badgeWindowManager.defaultDisplay
                width = android.util.DisplayMetrics().also(display::getRealMetrics).widthPixels
                val config = resources.getIdentifier("status_bar_height", "dimen", "android")
                if (config == 0) return null
                statusHeight = resources.getDimensionPixelSize(config)
                val activeWindows = windows
                val statusVisible = try {
                    activeWindows.any { window ->
                        if (window.type != AccessibilityWindowInfo.TYPE_SYSTEM) return@any false
                        val bounds = Rect().also(window::getBoundsInScreen)
                        bounds.top == 0 && bounds.width() >= width / 2 && bounds.height() in 1..statusHeight * 2
                    }
                } finally {
                    activeWindows.forEach { it.recycle() }
                }
                if (!statusVisible) return null
                cutoutBounds = when {
                    Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q -> display.cutout?.boundingRects.orEmpty()
                    Build.VERSION.SDK_INT == Build.VERSION_CODES.P -> {
                        val insets = legacyBadgeInsets ?: run {
                            requestLegacyBadgeInsets()
                            return null
                        }
                        insets.displayCutout?.boundingRects.orEmpty()
                    }
                    else -> emptyList()
                }
            }
            LearnedBadgePolicy.place(
                width, statusHeight, voiceDp(32), voiceDp(78), voiceDp(148), voiceDp(56), voiceDp(6),
                cutoutBounds.filter { it.top < statusHeight && it.bottom > 0 }
                    .map { LearnedBadgePolicy.Cutout(it.left, it.right) },
            )?.let { placement ->
                placement.copy(y = statusHeight + voiceDp(6))
            }
        }.getOrNull()
    }

    @RequiresApi(Build.VERSION_CODES.P)
    private fun requestLegacyBadgeInsets() {
        if (badgeInsetsProbe != null) return
        // Android 9 exposes the cutout through attached window insets.
        val probe = View(this).apply {
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            setOnApplyWindowInsetsListener { view, insets ->
                mainHandler.post {
                    if (badgeInsetsProbe === view) {
                        legacyBadgeInsets = insets
                        removeBadgeInsetsProbe()
                        refreshLearnedBadge()
                    }
                }
                insets
            }
        }
        badgeInsetsProbe = probe
        val params = WindowManager.LayoutParams(
            1, 1, WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN, PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.LEFT
            alpha = 0f
            layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
        }
        if (runCatching { badgeWindowManager.addView(probe, params) }.isSuccess) {
            mainHandler.postDelayed(badgeInsetsTimeout, 800L)
        } else {
            removeBadgeInsetsProbe()
        }
    }

    private fun removeBadgeInsetsProbe() {
        mainHandler.removeCallbacks(badgeInsetsTimeout)
        val probe = badgeInsetsProbe ?: return
        badgeInsetsProbe = null
        runCatching { badgeWindowManager.removeView(probe) }
    }

    private fun undoLearnedBadge() {
        val view = learnedBadge ?: return
        if (learnedBadgePlacement() == null) {
            hideLearnedBadge()
            return
        }
        val notices = badgeNotices
        view.isEnabled = false
        requestVocabulary("undo_learned", Bundle().apply {
            putStringArray("dictionaryIds", notices.map { it.dictionaryId }.toTypedArray())
        }) { ok, response ->
            if (ok) {
                val ids = response?.getStringArray("undoneIds").orEmpty()
                val words = LearnedBadgePolicy.terms(notices.filter { it.dictionaryId in ids })
                if (learnedBadge === view && badgeNotices == notices) hideLearnedBadge()
                val zh = resources.configuration.locales[0]?.language == "zh"
                Toast.makeText(this, if (zh) "已撤销学习 $words" else "Learning undone for $words", Toast.LENGTH_SHORT).show()
            } else {
                if (learnedBadge === view) view.isEnabled = true
                refreshLearnedBadge()
            }
        }
    }

    private fun hideLearnedBadge() {
        mainHandler.removeCallbacks(badgeFade)
        mainHandler.removeCallbacks(badgeVisibilityCheck)
        badgeNotices = emptyList()
        val view = learnedBadge ?: return
        learnedBadge = null
        view.animate().withEndAction(null).cancel()
        view.visibility = View.GONE
        runCatching { badgeWindowManager.removeView(view) }
    }

    private fun startVocabularyObservation(generation: Long) {
        if (generation == 0L || vocabularyGeneration == generation) return
        stopVocabularyObservation()
        vocabularyGeneration = generation
        val target = withScreenContextWindow { root, window, pkg ->
            val focused = root.findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
            if (focused == null) null else {
                val node = if (focused === root) AccessibilityNodeInfo.obtain(root) else focused
                if (!node.isEditable || !node.isFocused || node.packageName?.toString() != pkg ||
                    node.windowId != window.id || isScreenContextPassword(node)
                ) {
                    node.recycle()
                    null
                } else {
                    vocabularyNode = node
                    ScreenContextTarget(pkg, window.id.toString())
                }
            }
        }
        if (target == null) {
            stopVocabularyObservation()
            return
        }
        vocabularyPendingWindow = target
        requestVocabulary("active", Bundle().apply {
            putLong("generation", generation)
            putString("packageName", target.packageName)
            putString("windowIdentity", target.windowIdentity)
        }, true) { active, response ->
            val now = SystemClock.elapsedRealtime()
            val deadline = response?.getLong("deadline") ?: 0L
            if (!active || deadline <= now) {
                stopVocabularyObservation()
                return@requestVocabulary
            }
            vocabularyPendingWindow = null
            vocabularyWindow = target
            vocabularyWindowGeneration = generation
            vocabularyAnchorUntil = now + VOCABULARY_ANCHOR_POLL_MS
            mainHandler.post(vocabularyAnchorRead)
            mainHandler.postDelayed(vocabularyTimeout, deadline - now)
        }
    }

    private fun detachVocabularyNode() {
        mainHandler.removeCallbacks(vocabularyRead)
        mainHandler.removeCallbacks(vocabularyAnchorRead)
        mainHandler.removeCallbacks(vocabularyTimeout)
        vocabularyNode?.recycle()
        vocabularyNode = null
        vocabularyGeneration = 0L
        vocabularyPendingWindow = null
    }

    private fun stopVocabularyObservation(closeWindow: Boolean = false) {
        val active = vocabularyGeneration
        val bound = if (closeWindow) vocabularyWindowGeneration else 0L
        detachVocabularyNode()
        if (closeWindow) {
            vocabularyWindow = null
            vocabularyWindowGeneration = 0L
            mainHandler.removeCallbacks(vocabularyWindowRecheck)
        }
        for (generation in setOf(active, bound)) {
            if (generation == 0L) continue
            requestVocabulary("stop", Bundle().apply {
                putLong("generation", generation)
                putBoolean("closeWindow", closeWindow)
            }) { _, _ -> }
        }
    }

    private fun readVocabularyText(anchoring: Boolean) {
        if (vocabularyPendingWindow != null) return
        val node = vocabularyNode ?: return
        if (!node.refresh() || !node.isFocused) {
            // The foreground event owns this boundary and can tell an IME transition from focus loss.
            if (anchoring && SystemClock.elapsedRealtime() < vocabularyAnchorUntil) {
                mainHandler.postDelayed(vocabularyAnchorRead, VOCABULARY_ANCHOR_STEP_MS)
            }
            return
        }
        if (isScreenContextPassword(node) || isScreenContextBlockedPackage(node.packageName?.toString().orEmpty())) {
            stopVocabularyObservation(closeWindow = true)
            return
        }
        val text = if (node.isShowingHintText) "" else node.text
        if ((text?.length ?: 0) > VOCABULARY_MAX_FIELD) {
            stopVocabularyObservation()
            return
        }
        val snapshot = vocabularyText(text)
        if (snapshot != null) {
            reportVocabularySnapshot(snapshot, anchoring = anchoring)
        } else if (anchoring && SystemClock.elapsedRealtime() < vocabularyAnchorUntil) {
            mainHandler.postDelayed(vocabularyAnchorRead, VOCABULARY_ANCHOR_STEP_MS)
        }
    }

    private fun vocabularyText(text: CharSequence?): String? {
        if (text == null || text.length > VOCABULARY_MAX_FIELD) return null
        if (text is Spanned && text.getSpans(0, text.length, Any::class.java).any {
                text.getSpanFlags(it) and Spanned.SPAN_COMPOSING != 0
            }) return null
        return text.toString()
    }

    private fun reportVocabularySnapshot(text: String, previousText: String? = null, anchoring: Boolean = false) {
        requestVocabulary("observe", Bundle().apply {
            putLong("generation", vocabularyGeneration)
            putString("text", text)
            previousText?.let { putString("previousText", it) }
        }, true) { alive, response ->
            if (!alive) {
                detachVocabularyNode()
            } else if (response?.getBoolean("anchored") == true) {
                mainHandler.removeCallbacks(vocabularyAnchorRead)
            } else if (anchoring && SystemClock.elapsedRealtime() < vocabularyAnchorUntil) {
                mainHandler.postDelayed(vocabularyAnchorRead, VOCABULARY_ANCHOR_STEP_MS)
            }
        }
    }

    private fun vocabularyEvent(event: AccessibilityEvent) {
        val node = vocabularyNode ?: return
        if (vocabularyPendingWindow != null || event.eventType != AccessibilityEvent.TYPE_VIEW_TEXT_CHANGED) return
        val source = event.source ?: return
        try {
            if (source != node) return
            if (event.isPassword || isScreenContextPassword(source)) {
                stopVocabularyObservation(closeWindow = true)
                return
            }
            mainHandler.removeCallbacks(vocabularyRead)
            if (source.isShowingHintText || source.text?.isEmpty() == true || event.text.firstOrNull()?.isEmpty() == true) {
                reportVocabularySnapshot("", vocabularyText(event.beforeText))
            } else {
                mainHandler.postDelayed(vocabularyRead, VOCABULARY_SETTLE_DEBOUNCE_MS)
            }
        } finally {
            if (source !== node) source.recycle()
        }
    }

    private fun vocabularyForegroundChanged(target: ScreenContextTarget?, blocked: Boolean, event: AccessibilityEvent? = null) {
        if (blocked) {
            stopVocabularyObservation(closeWindow = true)
            return
        }
        if (target == null) {
            if (vocabularyWindow != null || vocabularyPendingWindow != null) {
                mainHandler.removeCallbacks(vocabularyWindowRecheck)
                mainHandler.postDelayed(vocabularyWindowRecheck, VOCABULARY_ANCHOR_STEP_MS)
            }
            return
        }
        mainHandler.removeCallbacks(vocabularyWindowRecheck)
        val pending = vocabularyPendingWindow
        if (pending != null && pending != target) stopVocabularyObservation(closeWindow = true)
        val window = vocabularyWindow ?: return
        if (window != target) {
            finishVocabularyBoundary(windowClosed = true)
        } else if (vocabularyPendingWindow == null && event?.windowId?.toString() == window.windowIdentity &&
            vocabularyNode?.let { !it.refresh() || !it.isFocused } == true
        ) {
            finishVocabularyBoundary(windowClosed = false)
        }
    }

    private fun finishVocabularyBoundary(windowClosed: Boolean) {
        val active = vocabularyGeneration
        val generation = if (windowClosed) vocabularyWindowGeneration else active
        if (generation == 0L) return
        val node = vocabularyNode
        val endingText = if (active == generation && node != null && node.refresh() &&
            !isScreenContextPassword(node) && !isScreenContextBlockedPackage(node.packageName?.toString().orEmpty())
        ) {
            vocabularyText(if (node.isShowingHintText) "" else node.text)
        } else null
        if (active == generation) detachVocabularyNode()
        if (windowClosed) {
            vocabularyWindow = null
            vocabularyWindowGeneration = 0L
        }
        requestVocabulary(if (windowClosed) "window_closed" else "focus_lost", Bundle().apply {
            putLong("generation", generation)
            endingText?.let { putString("text", it) }
        }) { _, _ -> }
    }

    private fun hideVocabularyCard() {
        vocabularyCardTimeout?.let { mainHandler.removeCallbacks(it) }
        vocabularyCardTimeout = null
        vocabularyCard?.let { view ->
            try { (getSystemService(WINDOW_SERVICE) as android.view.WindowManager).removeView(view) } catch (_: Exception) { }
        }
        vocabularyCard = null
    }

    private fun showVocabularyCard(json: String) {
        hideVocabularyCard()
        if (!OpenLessAndroidPreferences.overlayDisplayAllowed(this)) return
        val entries = try { org.json.JSONArray(json) } catch (_: Exception) { return }
        val now = System.currentTimeMillis()
        val pending = (0 until entries.length()).map { entries.getJSONObject(it) }.filter { it.optLong("expiresAtMs") > now }
        if (pending.isEmpty()) return
        val dark = resources.configuration.uiMode and android.content.res.Configuration.UI_MODE_NIGHT_MASK ==
            android.content.res.Configuration.UI_MODE_NIGHT_YES
        val cardBg = if (dark) 0xff22293a.toInt() else 0xfff7f8fc.toInt()
        val cardInk = if (dark) 0xfff0f4fc.toInt() else 0xff182238.toInt()
        val zh = resources.configuration.locales[0]?.language == "zh"
        val layout = android.widget.LinearLayout(this).apply {
            orientation = android.widget.LinearLayout.VERTICAL
            setPadding(voiceDp(16), voiceDp(14), voiceDp(16), voiceDp(14))
            background = android.graphics.drawable.GradientDrawable().apply {
                setColor(cardBg)
                cornerRadius = voiceDp(18).toFloat()
                setStroke(voiceDp(1), if (dark) 0xff3a455c.toInt() else 0xffd7deea.toInt())
            }
            addView(android.widget.TextView(context).apply {
                text = if (zh) "记住这个词？" else "Remember this word?"
                setTextColor(cardInk)
                textSize = 15f
                setTypeface(typeface, android.graphics.Typeface.BOLD)
            })
        }
        for (entry in pending) {
            val row = android.widget.LinearLayout(this).apply {
                gravity = android.view.Gravity.CENTER_VERTICAL
                setPadding(0, voiceDp(8), 0, 0)
            }
            row.addView(android.widget.TextView(this).apply {
                text = entry.optString("pattern") + " → " + entry.optString("replacement")
                setTextColor(cardInk)
                textSize = 14f
                maxLines = 2
            }, android.widget.LinearLayout.LayoutParams(0, -2, 1f))
            for (accept in listOf(true, false)) {
                row.addView(android.widget.Button(this).apply {
                    text = if (accept) "✓" else "×"
                    contentDescription = if (accept) {
                        if (zh) "加入词典" else "Add to dictionary"
                    } else {
                        if (zh) "忽略" else "Ignore"
                    }
                    minHeight = voiceDp(48)
                    minWidth = voiceDp(48)
                    setOnClickListener {
                        isEnabled = false
                        requestVocabulary("resolve", Bundle().apply {
                            putString("id", entry.getString("id"))
                            putBoolean("accept", accept)
                        }) { ok, _ ->
                            isEnabled = true
                            if (ok) refreshVocabularyCard()
                            else android.widget.Toast.makeText(
                                this@OpenLessAccessibilityService,
                                if (zh) "保存失败，请重试" else "Couldn't save. Try again.",
                                android.widget.Toast.LENGTH_SHORT,
                            ).show()
                        }
                    }
                }, android.widget.LinearLayout.LayoutParams(voiceDp(48), voiceDp(48)).apply {
                    marginStart = voiceDp(6)
                })
            }
            layout.addView(row)
        }
        val statusTop = if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.R) {
            (getSystemService(WINDOW_SERVICE) as android.view.WindowManager)
                .currentWindowMetrics.windowInsets
                .getInsets(android.view.WindowInsets.Type.statusBars() or android.view.WindowInsets.Type.displayCutout())
                .top
        } else {
            val id = resources.getIdentifier("status_bar_height", "dimen", "android")
            if (id == 0) voiceDp(24) else resources.getDimensionPixelSize(id)
        }
        val params = android.view.WindowManager.LayoutParams(
            voiceDp(340).coerceAtMost(resources.displayMetrics.widthPixels - voiceDp(24)),
            android.view.WindowManager.LayoutParams.WRAP_CONTENT,
            android.view.WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
            android.view.WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE,
            android.graphics.PixelFormat.TRANSLUCENT
        ).apply {
            gravity = android.view.Gravity.TOP or android.view.Gravity.END
            x = voiceDp(12)
            y = statusTop + voiceDp(8)
        }
        try {
            (getSystemService(WINDOW_SERVICE) as android.view.WindowManager).addView(layout, params)
            vocabularyCard = layout
            val timeout = Runnable { refreshVocabularyCard() }
            vocabularyCardTimeout = timeout
            mainHandler.postDelayed(timeout, (pending.minOf { it.getLong("expiresAtMs") } - now).coerceAtLeast(1L))
        } catch (_: Exception) { hideVocabularyCard() }
    }

    override fun onServiceConnected() {
        super.onServiceConnected()
        instance = this
        clearScreenContext()
        updateLearningWindowIdentity(null)
        updateLearningWindowIdentity(withScreenContextWindow { _, window, pkg ->
            ScreenContextTarget(pkg, window.id.toString())
        })
        serviceInfo = serviceInfo.apply {
            eventTypes = eventTypes or AccessibilityEvent.TYPE_WINDOW_CONTENT_CHANGED or
                AccessibilityEvent.TYPE_VIEW_SCROLLED
        }
        scheduleScreenContextCapture()
        candidateTileActive = true
        if (!observingDefaultIme) {
            contentResolver.registerContentObserver(
                Settings.Secure.getUriFor(Settings.Secure.DEFAULT_INPUT_METHOD), false, defaultImeObserver,
            )
            observingDefaultIme = true
        }
        requestCandidateTilePreferences(force = true)
        vocabularyEpoch++
        refreshVocabularyCard()
        requestVocabulary("current") { ok, response ->
            val generation = if (ok) response?.getLong("generation", 0L) ?: 0L else 0L
            if (vocabularyGeneration == 0L) startVocabularyObservation(generation)
        }
        updateKeyboardOverlayState()
        scheduleKeyboardOverlayRefresh()
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {
        if (event == null) return
        screenContextEvent(event)
        candidateTileActive = instance === this
        vocabularyEvent(event)
        when (event.eventType) {
            AccessibilityEvent.TYPE_VIEW_CLICKED -> {
                rememberFocusedEditable(event)
                updateCandidateBarSwitchTile(findInputMethodBounds())
            }
            AccessibilityEvent.TYPE_WINDOW_STATE_CHANGED,
            AccessibilityEvent.TYPE_WINDOWS_CHANGED -> {
                rememberFocusedEditable(event)
                updateKeyboardOverlayState()
                scheduleKeyboardOverlayRefresh()
            }
            AccessibilityEvent.TYPE_VIEW_FOCUSED,
            AccessibilityEvent.TYPE_VIEW_TEXT_CHANGED -> {
                rememberFocusedEditable(event)
                updateKeyboardOverlayState()
                scheduleKeyboardOverlayRefresh()
            }
        }
    }

    override fun onInterrupt() {
        clearScreenContext()
        stopCandidateTile()
        invalidateVocabularyLifecycle()
        invalidateSelectionTarget()
    }

    override fun onDestroy() {
        clearScreenContext()
        stopCandidateTile()
        if (observingDefaultIme) {
            contentResolver.unregisterContentObserver(defaultImeObserver)
            observingDefaultIme = false
        }
        invalidateVocabularyLifecycle()
        mainHandler.removeCallbacks(keyboardRefreshRunnable)
        invalidateEditableCache()
        invalidateSelectionTarget()
        if (instance === this) {
            instance = null
        }
        super.onDestroy()
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        candidateTile?.refreshAppearance()
        updateCandidateBarSwitchTile(findInputMethodBounds())
        legacyBadgeInsets = null
        if (badgeInsetsProbe != null || learnedBadge != null) {
            removeBadgeInsetsProbe()
            hideLearnedBadge()
            refreshLearnedBadge()
        }
    }

    private fun scheduleKeyboardOverlayRefresh() {
        mainHandler.removeCallbacks(keyboardRefreshRunnable)
        for (delayMs in KEYBOARD_REFRESH_DELAYS_MS) {
            mainHandler.postDelayed(keyboardRefreshRunnable, delayMs)
        }
    }

    private fun updateKeyboardOverlayState() {
        val imeBounds = findInputMethodBounds()
        updateCandidateBarSwitchTile(imeBounds)
        if (!OpenLessAndroidPreferences.overlayDisplayAllowed(this) || !shouldTrackKeyboard()) {
            return
        }
        if (!canDrawOverlays()) {
            return
        }
        val intent =
            Intent(this, OpenLessOverlayService::class.java).apply {
                action = OpenLessOverlayService.ACTION_KEYBOARD_CHANGED
                putExtra(OpenLessOverlayService.EXTRA_KEYBOARD_VISIBLE, imeBounds != null)
                imeBounds?.let {
                    putExtra(OpenLessOverlayService.EXTRA_KEYBOARD_TOP, it.top)
                    putExtra(OpenLessOverlayService.EXTRA_KEYBOARD_BOTTOM, it.bottom)
                }
            }
        try {
            Log.i(TAG, "keyboard overlay event visible=${imeBounds != null} bounds=$imeBounds")
            startService(intent)
        } catch (error: Throwable) {
            Log.w(TAG, "send keyboard overlay event failed", error)
        }
    }

    private fun findInputMethodBounds(): Rect? {
        val currentWindows = windows
        return try {
            currentWindows.firstNotNullOfOrNull { window ->
                if (window.type != AccessibilityWindowInfo.TYPE_INPUT_METHOD) null
                else Rect().also(window::getBoundsInScreen).takeUnless { it.isEmpty }
            }
        } finally {
            currentWindows.forEach { it.recycle() }
        }
    }

    private fun screenContextEvent(event: AccessibilityEvent) {
        if (event.isPassword) {
            clearScreenContext()
            updateLearningWindowIdentity(null)
            stopVocabularyObservation(closeWindow = true)
            return
        }
        when (event.eventType) {
            AccessibilityEvent.TYPE_WINDOW_STATE_CHANGED,
            AccessibilityEvent.TYPE_WINDOWS_CHANGED,
            AccessibilityEvent.TYPE_VIEW_FOCUSED,
            AccessibilityEvent.TYPE_VIEW_CLICKED -> {
                var blocked = false
                val target = withScreenContextWindow(onBlocked = { blocked = true }) { _, window, pkg ->
                    ScreenContextTarget(pkg, window.id.toString())
                }
                updateLearningWindowIdentity(target)
                vocabularyForegroundChanged(target, blocked, event)
                val foregroundChanged = target != screenContextTarget
                if (target == null || foregroundChanged) {
                    clearScreenContext()
                    screenContextTarget = target
                }
                if (target != null && (foregroundChanged || event.isFromScreenContextTarget(target))) {
                    scheduleScreenContextCapture()
                }
            }
            AccessibilityEvent.TYPE_WINDOW_CONTENT_CHANGED,
            AccessibilityEvent.TYPE_VIEW_SCROLLED,
            AccessibilityEvent.TYPE_VIEW_TEXT_CHANGED -> {
                if (screenContextTarget?.let { event.isFromScreenContextTarget(it) } == true) {
                    scheduleScreenContextCapture()
                }
            }
        }
    }

    private fun AccessibilityEvent.isFromScreenContextTarget(target: ScreenContextTarget): Boolean =
        windowId.toString() == target.windowIdentity && packageName?.toString() == target.packageName

    private fun scheduleScreenContextCapture() {
        if (instance !== this || screenContextCaptureScheduled) return
        screenContextCaptureScheduled = true
        val remaining = lastScreenContextCapture + ScreenContextCache.COLLECT_MIN_INTERVAL_MS -
            SystemClock.uptimeMillis()
        mainHandler.postDelayed(screenContextCapture, maxOf(250L, remaining))
    }

    private fun captureScreenContext() {
        if (instance !== this || !OpenLessAndroidPreferences.cursorContextEnabled(this)) {
            clearScreenContext()
            return
        }
        val captured = withScreenContextWindow { root, window, pkg ->
            lastScreenContextCapture = SystemClock.uptimeMillis()
            val viewport = Rect().also(window::getBoundsInScreen)
            ScreenContextTarget(pkg, window.id.toString()) to collectVisibleScreenText(root, viewport, pkg)
        }
        if (captured == null) {
            clearScreenContext()
            return
        }
        val (target, text) = captured
        mainHandler.removeCallbacks(screenContextExpiry)
        screenContextTarget = target
        val snapshot = text?.let {
            ScreenContextCache.Snapshot(target.packageName, target.windowIdentity, System.currentTimeMillis(), it)
        }
        if (snapshot == null || !ScreenContextCache.writeSnapshot(noBackupFilesDir, snapshot)) {
            discardScreenContextSnapshot()
            return
        }
        mainHandler.postDelayed(screenContextExpiry, ScreenContextCache.TTL_MS)
    }

    private fun clearScreenContext() {
        mainHandler.removeCallbacks(screenContextCapture)
        mainHandler.removeCallbacks(screenContextExpiry)
        screenContextCaptureScheduled = false
        screenContextTarget = null
        discardScreenContextSnapshot()
    }

    private fun discardScreenContextSnapshot() {
        ScreenContextCache.clearSnapshot(noBackupFilesDir)
    }

    private fun updateLearningWindowIdentity(target: ScreenContextTarget?) {
        if (target == null) {
            ScreenContextCache.clearWindowIdentity(noBackupFilesDir)
            learningWindowIdentity = null
        } else if (target != learningWindowIdentity && OpenLessAndroidPreferences.vocabularyLearningEnabled(this) &&
            ScreenContextCache.writeWindowIdentity(noBackupFilesDir, target.packageName, target.windowIdentity)
        ) {
            learningWindowIdentity = target
        }
    }

    private fun <T> withScreenContextWindow(
        onBlocked: () -> Unit = {},
        read: (AccessibilityNodeInfo, AccessibilityWindowInfo, String) -> T,
    ): T? = runCatching {
        if (screenContextKeyguard?.isKeyguardLocked != false) {
            onBlocked()
            return null
        }
        val currentWindows = windows
        try {
            // Touches on the IME or its switch tile may temporarily change the active window.
            // A focused system window, unlike the keyboard, blocks capture of the app behind it.
            val foreground = currentWindows.asSequence().filterNot {
                it.type == AccessibilityWindowInfo.TYPE_INPUT_METHOD ||
                    it.type == AccessibilityWindowInfo.TYPE_ACCESSIBILITY_OVERLAY
            }
            val focusedWindow = foreground.firstOrNull { it.isFocused }
            if (focusedWindow != null && focusedWindow.type != AccessibilityWindowInfo.TYPE_APPLICATION) {
                onBlocked()
                return null
            }
            val window = (foreground.firstOrNull { it.isActive } ?: focusedWindow) ?: return null
            if (window.type != AccessibilityWindowInfo.TYPE_APPLICATION) {
                onBlocked()
                return null
            }
            val root = (if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) window.getRoot(0)
                else window.root) ?: return null
            try {
                val pkg = root.packageName?.toString()?.takeIf { it.isNotBlank() } ?: return null
                if (isScreenContextBlockedPackage(pkg) || isScreenContextPassword(root)) {
                    onBlocked()
                    return null
                }
                val focused = root.findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
                if (focused != null) {
                    try {
                        val focusedPkg = focused.packageName?.toString() ?: return null
                        if (focusedPkg != pkg || isScreenContextPassword(focused)) {
                            onBlocked()
                            return null
                        }
                    } finally {
                        if (focused !== root) focused.recycle()
                    }
                }
                read(root, window, pkg)
            } finally {
                root.recycle()
            }
        } finally {
            currentWindows.forEach { it.recycle() }
        }
    }.getOrNull()

    private fun isScreenContextBlockedPackage(pkg: String): Boolean =
        pkg.isBlank() || pkg == packageName || pkg == "com.vocaloom.app" || pkg == "com.openless.app" ||
            pkg == "android" || pkg == "com.android.systemui" || pkg == "com.android.settings" ||
            pkg == "com.miui.securitycenter" || pkg.endsWith(".permissioncontroller") ||
            pkg.endsWith(".packageinstaller") || ImePrivacyPolicy.isSensitivePackage(pkg)

    private fun isScreenContextPassword(node: AccessibilityNodeInfo): Boolean =
        node.isPassword || ImeLearningPolicy.isPassword(node.inputType)

    private fun collectVisibleScreenText(root: AccessibilityNodeInfo, viewport: Rect, pkg: String): String? {
        val text = ScreenContextCache.VisibleText()
        val bounds = Rect()
        val pending = ArrayDeque<Pair<AccessibilityNodeInfo, Int>>().apply { addLast(root to 0) }
        var remainingNodes = ScreenContextCache.MAX_NODES - 1
        try {
            while (pending.isNotEmpty() && !text.isFull) {
                val (node, depth) = pending.removeFirst()
                try {
                    if (!node.isVisibleToUser || node.packageName?.toString() != pkg) continue
                    node.getBoundsInScreen(bounds)
                    if (!Rect.intersects(bounds, viewport)) continue
                    if (isScreenContextPassword(node)) return null
                    if (node.isEditable) continue
                    node.text?.let(text::add)
                    if (depth == 10 || text.isFull) continue
                    for (index in 0 until minOf(node.childCount, remainingNodes)) {
                        remainingNodes--
                        // Disable platform subtree prefetch so the node budget also bounds retrieval.
                        val child = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU)
                            node.getChild(index, 0) else node.getChild(index)
                        if (child != null) pending.addLast(child to depth + 1)
                    }
                } finally {
                    if (node !== root) node.recycle()
                }
            }
            return text.result().takeIf { it.isNotBlank() }
        } finally {
            pending.forEach { (node, _) -> if (node !== root) node.recycle() }
        }
    }

    private fun requestCandidateTilePreferences(force: Boolean = false) {
        val now = SystemClock.uptimeMillis()
        if (!force && now - lastCandidatePrefsRequest < CANDIDATE_PREFS_REFRESH_MS) return
        lastCandidatePrefsRequest = now
        val epoch = candidateTileEpoch
        OpenLessVocabularyIpc.request(this, "tile_prefs") { ok, response ->
            if (!candidateTileActive || epoch != candidateTileEpoch || instance !== this) return@request
            candidateTileEnabled = ok && response?.getBoolean("enabled") == true
            candidateTileOffsetDp = if (ok) {
                VocaLoomSwitchBridge.clampCandidateTileYOffsetDp(response?.getInt("yOffsetDp") ?: 0)
            } else 0
            updateCandidateBarSwitchTile(findInputMethodBounds())
        }
    }

    private fun defaultInputMethod(): String? = runCatching {
        Settings.Secure.getString(contentResolver, Settings.Secure.DEFAULT_INPUT_METHOD)
    }.getOrNull()

    private fun isVocaLoomCurrentlyActiveIme(defaultIme: String?): Boolean =
        CandidateBarTilePolicy.isOwnIme(defaultIme, packageName)

    private fun isFocusedNodeSensitiveOrPassword(): Boolean {
        val root = rootInActiveWindow ?: return true
        return try {
            if (root.isPassword || ImePrivacyPolicy.isSensitivePackage(root.packageName?.toString())) return true
            val focused = root.findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
                ?: findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
                ?: return true
            try {
                val targetPackage = focused.packageName?.toString()
                focused.isPassword || ImeLearningPolicy.isPassword(focused.inputType) ||
                    targetPackage.isNullOrBlank() || ImePrivacyPolicy.isSensitivePackage(targetPackage)
            } finally {
                if (focused !== root) focused.recycle()
            }
        } finally {
            root.recycle()
        }
    }

    private fun canShowCandidateTile(imeBounds: Rect?, defaultIme: String?): Boolean {
        if (!candidateTileEnabled || imeBounds == null) return false
        return CandidateBarTilePolicy.shouldShowTile(
            enabled = true,
            imeTop = imeBounds.top,
            imeBottom = imeBounds.bottom,
            defaultIme = defaultIme,
            ownPackageName = packageName,
            sensitiveOrPassword = isFocusedNodeSensitiveOrPassword(),
        )
    }

    private fun updateCandidateBarSwitchTile(imeBounds: Rect?) {
        mainHandler.removeCallbacks(candidateTileRefresh)
        if (!candidateTileActive || imeBounds == null) {
            removeCandidateTile()
            return
        }
        val defaultIme = defaultInputMethod()
        if (defaultIme.isNullOrBlank() || isVocaLoomCurrentlyActiveIme(defaultIme)) {
            removeCandidateTile()
            return
        }
        requestCandidateTilePreferences()
        val untilRefresh = lastCandidatePrefsRequest + CANDIDATE_PREFS_REFRESH_MS - SystemClock.uptimeMillis()
        mainHandler.postDelayed(candidateTileRefresh, untilRefresh.coerceAtLeast(1L))
        if (!canShowCandidateTile(imeBounds, defaultIme)) {
            removeCandidateTile()
            return
        }
        val params = candidateTileLayout(imeBounds)
        if (params == null) {
            removeCandidateTile()
            return
        }
        try {
            val view = candidateTile
            if (view == null) {
                val tile = CandidateBarWaveTileView(this).apply {
                    setOnClickListener { switchFromCandidateTile(this) }
                }
                candidateTileWindowManager.addView(tile, params)
                candidateTile = tile
            } else {
                val current = view.layoutParams as WindowManager.LayoutParams
                if (current.x != params.x || current.y != params.y ||
                    current.width != params.width || current.height != params.height
                ) candidateTileWindowManager.updateViewLayout(view, params)
            }
        } catch (error: RuntimeException) {
            Log.w(TAG, "Could not place the voice switch tile", error)
            removeCandidateTile()
        }
    }

    private fun candidateTileLayout(imeBounds: Rect): WindowManager.LayoutParams? {
        val display = Rect(0, 0, resources.displayMetrics.widthPixels, resources.displayMetrics.heightPixels)
        val safe = Rect(display)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val metrics = candidateTileWindowManager.maximumWindowMetrics
            val insets = metrics.windowInsets.getInsetsIgnoringVisibility(
                WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout(),
            )
            display.set(metrics.bounds)
            safe.set(display.left + insets.left, display.top + insets.top,
                display.right - insets.right, display.bottom - insets.bottom)
        }
        val width = voiceDp(44)
        val height = voiceDp(36)
        val margin = voiceDp(4)
        val right = minOf(safe.right, imeBounds.right) - margin
        val maxTop = minOf(safe.bottom, imeBounds.bottom) - height
        if (right - width < maxOf(safe.left, imeBounds.left) || maxTop < safe.top) return null

        return WindowManager.LayoutParams(
            width, height, WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.END
            x = display.right - right
            y = CandidateBarTilePolicy.computeTileTopPx(
                imeBounds.top, voiceDp(3), voiceDp(candidateTileOffsetDp), safe.top, maxTop,
            ) - display.top
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) setFitInsetsTypes(0)
            setTitle("VocaLoom voice switch")
        }
    }

    private fun switchFromCandidateTile(tile: CandidateBarWaveTileView) {
        if (!candidateTileActive || candidateTile !== tile ||
            !canShowCandidateTile(findInputMethodBounds(), defaultInputMethod())
        ) {
            removeCandidateTile()
            return
        }
        tile.isEnabled = false
        OpenLessVocabularyIpc.request(this, "switch_to_vocaloom") { _, _ ->
            if (candidateTile === tile) {
                tile.isEnabled = true
                updateCandidateBarSwitchTile(findInputMethodBounds())
            }
        }
    }

    private fun stopCandidateTile() {
        candidateTileActive = false
        candidateTileEpoch++
        candidateTileEnabled = false
        lastCandidatePrefsRequest = -CANDIDATE_PREFS_REFRESH_MS
        mainHandler.removeCallbacks(candidateTileRefresh)
        removeCandidateTile()
    }

    private fun removeCandidateTile() {
        val tile = candidateTile ?: return
        candidateTile = null
        tile.visibility = View.GONE
        try {
            candidateTileWindowManager.removeView(tile)
        } catch (_: IllegalArgumentException) { /* The system already removed the window. */ }
    }

    private class CandidateBarWaveTileView(context: Context) : View(context) {
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
        private var keyColor = Color.WHITE
        private var waveColor = 0xff1f2937.toInt()
        private var shadowColor = Color.argb(42, 0, 0, 0)

        init {
            layoutDirection = LAYOUT_DIRECTION_LTR
            isFocusable = true
            refreshAppearance()
        }

        fun refreshAppearance() {
            val dark = resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK ==
                Configuration.UI_MODE_NIGHT_YES
            val fallback = if (dark) 0xff45474a.toInt() else Color.WHITE
            keyColor = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                val color = if (dark) android.R.color.system_neutral2_700 else android.R.color.system_neutral1_0
                runCatching { context.getColor(color) }.getOrDefault(fallback)
            } else fallback
            waveColor = if (dark) 0xffe8eaed.toInt() else 0xff1f2937.toInt()
            shadowColor = Color.argb(if (dark) 85 else 42, 0, 0, 0)
            contentDescription = if (resources.configuration.locales[0]?.language == "zh")
                "切换到 VocaLoom 语音键盘" else "Switch to VocaLoom voice keyboard"
            invalidate()
        }

        override fun getAccessibilityClassName(): CharSequence = "android.widget.Button"

        override fun drawableStateChanged() {
            super.drawableStateChanged()
            invalidate()
        }

        override fun onDraw(canvas: Canvas) {
            val density = resources.displayMetrics.density
            val radius = 6.5f * density
            val faceBottom = height - density
            paint.style = Paint.Style.FILL
            paint.color = shadowColor
            canvas.drawRoundRect(0f, density, width.toFloat(), height.toFloat(), radius, radius, paint)
            paint.color = keyColor
            canvas.drawRoundRect(0f, 0f, width.toFloat(), faceBottom, radius, radius, paint)
            if (isPressed) {
                paint.color = (waveColor and 0x00ffffff) or 0x26000000
                canvas.drawRoundRect(0f, 0f, width.toFloat(), faceBottom, radius, radius, paint)
            }
            paint.color = waveColor
            paint.strokeWidth = 2f * density
            paint.strokeCap = Paint.Cap.ROUND
            val centerY = faceBottom / 2f
            for (bar in -2..2) {
                val centerX = width / 2f + bar * 4f * density
                val amplitude = (7 - 2 * kotlin.math.abs(bar)) * density
                canvas.drawLine(centerX, centerY - amplitude, centerX, centerY + amplitude, paint)
            }
        }
    }

    private fun shouldTrackKeyboard(): Boolean {
        return OpenLessAndroidPreferences.isKeyboardOverlayTrigger(this)
    }

    private fun canDrawOverlays(): Boolean {
        return OpenLessPermissionBridge.canDrawOverlaysSafely(this)
    }

    private fun performSelectionReplaceInternal(
        generation: Long,
        replacementText: String,
    ): AccessibilityPasteResult {
        if (replacementText.isEmpty()) return AccessibilityPasteResult.PASTE_REJECTED
        val captured = capturedSelection
        if (captured == null || generation == 0L || generation != selectionGeneration) {
            return AccessibilityPasteResult.TARGET_CHANGED
        }
        val capturedNode = capturedSelectionNode
        val root = rootInActiveWindow ?: return AccessibilityPasteResult.NO_FOCUSED_EDITOR
        val target = try {
            // The main panel temporarily owns focus until its task moves to the background.
            if (root.packageName?.toString() == this.packageName) {
                return AccessibilityPasteResult.NO_FOCUSED_EDITOR
            }
            root.findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
                ?: root.findFocus(AccessibilityNodeInfo.FOCUS_ACCESSIBILITY)
        } finally {
            root.recycle()
        } ?: run {
            invalidateSelectionTarget()
            return AccessibilityPasteResult.TARGET_CHANGED
        }
        return try {
            if (capturedNode == null || !capturedNode.refresh()) {
                invalidateSelectionTarget()
                return AccessibilityPasteResult.TARGET_CHANGED
            }
            val currentText = nodeText(target)
            val start = target.textSelectionStart
            val end = target.textSelectionEnd
            val packageName = target.packageName?.toString()
            if (target.isPassword ||
                packageName == this.packageName ||
                !OpenLessAccessibilityTarget.isPasteTarget(target) ||
                !target.isFocused ||
                !OpenLessAccessibilityTarget.isFieldTargetValid(currentText, start, end) ||
                !captured.matches(target == capturedNode, packageName, target.windowId, currentText, start, end)
            ) {
                invalidateSelectionTarget()
                AccessibilityPasteResult.TARGET_CHANGED
            } else {
                val replaced = captured.replaceTarget(currentText, replacementText)
                    ?: return AccessibilityPasteResult.TARGET_CHANGED
                val args = Bundle().apply {
                    putCharSequence(
                        AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE,
                        replaced,
                    )
                }
                if (!target.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args)) {
                    AccessibilityPasteResult.PASTE_REJECTED
                } else {
                    waitOffMainThread(PASTE_VERIFY_DELAY_MS)
                    if (target.refresh() && nodeText(target) == replaced) {
                        invalidateSelectionTarget()
                        AccessibilityPasteResult.SUCCESS
                    } else {
                        AccessibilityPasteResult.PASTE_REJECTED
                    }
                }
            }
        } finally {
            target.recycle()
        }
    }

    private fun invalidateSelectionTarget() {
        capturedSelectionNode?.recycle()
        capturedSelectionNode = null
        capturedSelection = null
    }

    private fun captureSelectionTargetInternal(): String {
        invalidateSelectionTarget()
        val root = rootInActiveWindow ?: return ""
        val target = try {
            root.findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
                ?: root.findFocus(AccessibilityNodeInfo.FOCUS_ACCESSIBILITY)
        } finally {
            root.recycle()
        } ?: return ""
        return try {
            val text = nodeText(target)
            val start = target.textSelectionStart
            val end = target.textSelectionEnd
            val packageName = target.packageName?.toString().orEmpty()
            if (target.isPassword ||
                packageName == this.packageName ||
                !OpenLessAccessibilityTarget.isPasteTarget(target) ||
                !target.isFocused ||
                !OpenLessAccessibilityTarget.isFieldTargetValid(text, start, end)
            ) {
                capturedSelection = null
                ""
            } else {
                val nextGeneration = selectionGeneration + 1L
                selectionGeneration = if (nextGeneration == 0L) 1L else nextGeneration
                capturedSelectionNode = AccessibilityNodeInfo.obtain(target)
                capturedSelection = OpenLessAccessibilitySelection(
                    packageName = packageName,
                    windowId = target.windowId,
                    selectionStart = start,
                    selectionEnd = end,
                    sourceText = text,
                )
                "${selectionGeneration}|$packageName|${target.windowId}|$start|$end|$text"
            }
        } finally {
            target.recycle()
        }
    }

    private fun performPasteToFocusedFieldInternal(
        pasteText: String? = null
    ): AccessibilityPasteResult {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            Log.w(TAG, "sync paste requested on the accessibility main thread")
            return AccessibilityPasteResult.TIMEOUT
        }
        val latch = CountDownLatch(1)
        val result = AtomicReference(AccessibilityPasteResult.TIMEOUT)
        performPasteToFocusedFieldAsync(pasteText) { pasteResult ->
            result.set(pasteResult)
            latch.countDown()
        }
        return try {
            if (!latch.await(PASTE_COMMAND_TIMEOUT_MS, TimeUnit.MILLISECONDS)) {
                AccessibilityPasteResult.TIMEOUT
            } else {
                result.get()
            }
        } catch (_: InterruptedException) {
            Thread.currentThread().interrupt()
            AccessibilityPasteResult.TIMEOUT
        }
    }

    private fun performPasteToFocusedFieldAsync(
        pasteText: String?,
        callback: (AccessibilityPasteResult) -> Unit,
    ) {
        mainHandler.post {
            val target = findEditableTarget()
            if (target == null) {
                callback(AccessibilityPasteResult.NO_FOCUSED_EDITOR)
                return@post
            }
            target.performAction(AccessibilityNodeInfo.ACTION_FOCUS)
            pasteWithRetryOrSetTextAsync(target, pasteText) { ok ->
                try {
                    callback(
                        if (ok) AccessibilityPasteResult.SUCCESS
                        else AccessibilityPasteResult.PASTE_REJECTED,
                    )
                } finally {
                    target.recycle()
                }
            }
        }
    }

    private fun rememberFocusedEditable(event: AccessibilityEvent) {
        val source = event.source ?: return
        try {
            if (OpenLessAccessibilityTarget.isPasteTarget(source)) {
                cacheEditableTarget(source)
                return
            }
            editableFocusedNode(source, AccessibilityNodeInfo.FOCUS_INPUT)?.let { focused ->
                cacheEditableTarget(focused)
                focused.recycle()
                return
            }
            editableFocusedNode(source, AccessibilityNodeInfo.FOCUS_ACCESSIBILITY)?.let { focused ->
                cacheEditableTarget(focused)
                focused.recycle()
            }
        } finally {
            source.recycle()
        }
    }

    private fun invalidateEditableCache() {
        lastEditableFocus?.recycle()
        lastEditableFocus = null
    }

    private fun findEditableTarget(): AccessibilityNodeInfo? {
        lastEditableFocus?.let { cached ->
            if (cached.refresh() && OpenLessAccessibilityTarget.isPasteTarget(cached)) {
                return AccessibilityNodeInfo.obtain(cached)
            }
        }

        val activeRoot = rootInActiveWindow
        val activePackage = activeRoot?.packageName?.toString()
        var pasteTargetsInActive = 0
        if (activeRoot != null) {
            try {
                pasteTargetsInActive = countPasteTargetsInTree(activeRoot, 0)
                findEditableInRoot(activeRoot)?.let { found ->
                    return found
                }
            } finally {
                activeRoot.recycle()
            }
        }

        for (window in windows) {
            if (window.type == AccessibilityWindowInfo.TYPE_INPUT_METHOD) {
                continue
            }
            val root = window.root ?: continue
            try {
                findEditableInRoot(root)?.let { found ->
                    return found
                }
            } finally {
                root.recycle()
            }
        }

        Log.w(
            TAG,
            "findEditableTarget failed activeRoot=$activePackage windowCount=${windows.size} hadCache=${lastEditableFocus != null} pasteTargetsInActive=$pasteTargetsInActive",
        )
        invalidateEditableCache()
        return null
    }

    private fun findEditableInRoot(root: AccessibilityNodeInfo): AccessibilityNodeInfo? {
        editableFocusedNode(root, AccessibilityNodeInfo.FOCUS_INPUT)?.let { fresh ->
            cacheEditableTarget(fresh)
            return fresh
        }
        editableFocusedNode(root, AccessibilityNodeInfo.FOCUS_ACCESSIBILITY)?.let { fresh ->
            cacheEditableTarget(fresh)
            return fresh
        }

        lastEditableFocus?.let { cached ->
            if (OpenLessAccessibilityTarget.isValidCachedEditable(cached, root)) {
                return AccessibilityNodeInfo.obtain(cached)
            }
        }

        return findEditableInTree(root, 0)?.also { found ->
            cacheEditableTarget(found)
        }
    }

    private fun editableFocusedNode(
        root: AccessibilityNodeInfo,
        focusType: Int,
    ): AccessibilityNodeInfo? {
        val focused = root.findFocus(focusType) ?: return null
        return try {
            if (OpenLessAccessibilityTarget.isPasteTarget(focused)) {
                AccessibilityNodeInfo.obtain(focused)
            } else {
                null
            }
        } finally {
            focused.recycle()
        }
    }

    private fun findEditableInTree(
        node: AccessibilityNodeInfo,
        depth: Int,
    ): AccessibilityNodeInfo? {
        if (depth > MAX_EDITABLE_SEARCH_DEPTH) return null
        var firstCandidate: AccessibilityNodeInfo? = null
        if (OpenLessAccessibilityTarget.isPasteTarget(node)) {
            if (node.isFocused) {
                return AccessibilityNodeInfo.obtain(node)
            }
            firstCandidate = AccessibilityNodeInfo.obtain(node)
        }
        for (index in 0 until node.childCount) {
            val child = node.getChild(index) ?: continue
            try {
                findEditableInTree(child, depth + 1)?.let { found ->
                    firstCandidate?.recycle()
                    return found
                }
            } finally {
                child.recycle()
            }
        }
        return firstCandidate
    }

    private fun countPasteTargetsInTree(node: AccessibilityNodeInfo, depth: Int): Int {
        if (depth > MAX_EDITABLE_SEARCH_DEPTH) return 0
        var count = if (OpenLessAccessibilityTarget.isPasteTarget(node)) 1 else 0
        for (index in 0 until node.childCount) {
            val child = node.getChild(index) ?: continue
            try {
                count += countPasteTargetsInTree(child, depth + 1)
            } finally {
                child.recycle()
            }
        }
        return count
    }

    private fun cacheEditableTarget(target: AccessibilityNodeInfo) {
        lastEditableFocus?.recycle()
        lastEditableFocus = AccessibilityNodeInfo.obtain(target)
    }

    private fun pasteWithRetryOrSetTextAsync(
        target: AccessibilityNodeInfo,
        pasteText: String?,
        callback: (Boolean) -> Unit,
    ) {
        val effectiveText = pasteText?.takeIf { it.isNotEmpty() } ?: clipboardText()
        if (effectiveText.isEmpty()) {
            callback(false)
            return
        }
        val beforeText = nodeText(target)
        fun finishFallback() {
            val setText = appendClipboardTextWithSetText(target, effectiveText)
            mainHandler.postDelayed({
                val verified =
                    setText &&
                        target.refresh() &&
                        pasteAppearsApplied(beforeText, nodeText(target), effectiveText)
                Log.i(
                    TAG,
                    "paste=false setText=$setText verified=$verified package=${target.packageName}",
                )
                callback(verified)
            }, PASTE_VERIFY_DELAY_MS)
        }
        fun attempt(index: Int) {
            if (target.performAction(AccessibilityNodeInfo.ACTION_PASTE)) {
                mainHandler.postDelayed({
                    if (
                        target.refresh() &&
                            pasteAppearsApplied(beforeText, nodeText(target), effectiveText)
                    ) {
                        Log.i(
                            TAG,
                            "paste=true verified attempt=${index + 1} package=${target.packageName}",
                        )
                        callback(true)
                    } else {
                        Log.w(
                            TAG,
                            "paste=unverified attempt=${index + 1} package=${target.packageName}",
                        )
                        if (index + 1 < PASTE_RETRY_COUNT) {
                            mainHandler.postDelayed({ attempt(index + 1) }, PASTE_RETRY_DELAY_MS)
                        } else {
                            finishFallback()
                        }
                    }
                }, PASTE_VERIFY_DELAY_MS)
            } else if (index + 1 < PASTE_RETRY_COUNT) {
                mainHandler.postDelayed({ attempt(index + 1) }, PASTE_RETRY_DELAY_MS)
            } else {
                finishFallback()
            }
        }
        mainHandler.postDelayed({ attempt(0) }, PASTE_INITIAL_DELAY_MS)
    }

    private fun nodeText(target: AccessibilityNodeInfo): String {
        return target.text?.toString().orEmpty()
    }

    private fun pasteAppearsApplied(
        beforeText: String,
        afterText: String,
        clipboardText: String,
    ): Boolean {
        return OpenLessPasteVerification.pasteAppearsApplied(beforeText, afterText, clipboardText)
    }

    private fun appendClipboardTextWithSetText(
        target: AccessibilityNodeInfo,
        pasteText: String,
    ): Boolean {
        if (target.isPassword) return false
        val existingText = target.text?.toString().orEmpty()
        val args =
            Bundle().apply {
                putCharSequence(
                    AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE,
                    existingText + pasteText,
                )
            }
        return target.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args)
    }

    private fun clipboardText(): String {
        val clipboard =
            getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return ""
        val clip = clipboard.primaryClip ?: return ""
        if (clip.itemCount <= 0) return ""
        return clip.getItemAt(0)?.coerceToText(this)?.toString().orEmpty()
    }

    /** Wait for a settle delay without sleeping on the accessibility main thread. */
    private fun waitOffMainThread(delayMs: Long) {
        if (delayMs <= 0L) return
        if (Looper.myLooper() == Looper.getMainLooper()) {
            Log.w(TAG, "refusing to block the accessibility main thread for ${delayMs}ms")
            return
        }
        val latch = CountDownLatch(1)
        mainHandler.postDelayed({ latch.countDown() }, delayMs)
        try {
            latch.await(delayMs + 250L, TimeUnit.MILLISECONDS)
        } catch (_: InterruptedException) {
            Thread.currentThread().interrupt()
        }
    }

    private fun captureSelectedTextFromFocusedNode(): String {
        val root = rootInActiveWindow ?: return ""
        try {
            val focused =
                root.findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
                    ?: root.findFocus(AccessibilityNodeInfo.FOCUS_ACCESSIBILITY)
            focused?.let {
                return try {
                    selectedTextFromNode(it)
                } finally {
                    it.recycle()
                }
            }
            return selectedTextFromTree(root)
        } finally {
            root.recycle()
        }
    }

    private fun selectedTextFromTree(node: AccessibilityNodeInfo?): String {
        if (node == null) return ""
        selectedTextFromNode(node)
            .takeIf { it.isNotBlank() }
            ?.let {
                return it
            }
        for (index in 0 until node.childCount) {
            val child = node.getChild(index) ?: continue
            try {
                selectedTextFromTree(child)
                    .takeIf { it.isNotBlank() }
                    ?.let {
                        return it
                    }
            } finally {
                child.recycle()
            }
        }
        return ""
    }

    private fun selectedTextFromNode(node: AccessibilityNodeInfo): String {
        val text = node.text?.toString() ?: return ""
        val start = node.textSelectionStart
        val end = node.textSelectionEnd
        if (start < 0 || end < 0 || start == end) return ""
        val from = minOf(start, end).coerceIn(0, text.length)
        val to = maxOf(start, end).coerceIn(0, text.length)
        if (from >= to) return ""
        return text.substring(from, to)
    }

    companion object {
        internal fun sendVocabularyCommand(operation: String, generation: Long = 0L) {
            val context = OpenLessAppContext.context ?: return
            val intent = Intent(context, OpenLessAccessibilityCommandReceiver::class.java).apply {
                action = OpenLessAccessibilityCommandReceiver.ACTION_VOCABULARY
                putExtra("operation", operation)
                putExtra("generation", generation)
            }
            try { context.sendBroadcast(intent) } catch (_: Throwable) { }
        }

        internal fun handleVocabularyCommand(intent: Intent) {
            val service = instance ?: return
            val generation = intent.getLongExtra("generation", 0L)
            service.postVocabulary {
                when (intent.getStringExtra("operation")) {
                    "arm" -> service.startVocabularyObservation(generation)
                    "disarm" -> if (service.vocabularyGeneration == generation) service.detachVocabularyNode()
                    "refresh" -> service.refreshVocabularyCard()
                }
            }
        }

        @Keep @JvmStatic fun armVocabularyObservation(generation: Long) = sendVocabularyCommand("arm", generation)
        @Keep @JvmStatic fun disarmVocabularyObservation(generation: Long) = sendVocabularyCommand("disarm", generation)
        @Keep @JvmStatic fun refreshVocabularyNotices() = sendVocabularyCommand("refresh")
        /** Matches [isEnabled] / Settings.Secure component id format (full class name). */
        @JvmStatic
        fun serviceComponentId(): String =
            "${BuildConfig.APPLICATION_ID}/${OpenLessAccessibilityService::class.java.name}"

        @Volatile
        var instance: OpenLessAccessibilityService? = null
            private set

        @JvmStatic
        @Keep
        fun pasteToFocusedField(): Boolean {
            return pasteToFocusedFieldWithResult("") == AccessibilityPasteResult.SUCCESS
        }

        @JvmStatic
        @Keep
        fun pasteToFocusedFieldResult(text: String): String {
            return pasteToFocusedFieldWithResult(text).reason
        }

        @JvmStatic
        @Keep
        fun captureSelectedText(): String {
            instance?.let {
                return it.captureSelectedTextFromFocusedNode()
            }
            return captureSelectedTextFromAccessibilityProcess()
        }

        /** Captures a versioned target fingerprint for a later selection replace. */
        @JvmStatic
        @Keep
        fun captureSelectionTarget(): String {
            instance?.let {
                return it.captureSelectionTargetInternal()
            }
            val context = OpenLessAppContext.context ?: return ""
            val latch = CountDownLatch(1)
            val target = AtomicReference("")
            val receiver = object : ResultReceiver(null) {
                override fun onReceiveResult(resultCode: Int, resultData: Bundle?) {
                    if (resultCode == AccessibilityPasteResult.SUCCESS.code) {
                        target.set(
                            resultData?.getString(
                                OpenLessAccessibilityCommandReceiver.EXTRA_SELECTION_TARGET,
                            ).orEmpty(),
                        )
                    }
                    latch.countDown()
                }
            }
            return try {
                val intent = Intent(
                    context,
                    OpenLessAccessibilityCommandReceiver::class.java,
                ).apply {
                    action = OpenLessAccessibilityCommandReceiver.ACTION_CAPTURE_SELECTION_TARGET
                    putExtra(OpenLessAccessibilityCommandReceiver.EXTRA_RESULT_RECEIVER, receiver)
                }
                context.sendBroadcast(intent)
                if (latch.await(SELECTION_COMMAND_TIMEOUT_MS, TimeUnit.MILLISECONDS)) {
                    target.get()
                } else {
                    Log.w(TAG, "accessibility selection target command timed out")
                    ""
                }
            } catch (error: Throwable) {
                Log.w(TAG, "send accessibility selection target command failed", error)
                ""
            }
        }

        /** Replaces the captured range or complete captured field; no append/paste fallback. */
        @JvmStatic
        @Keep
        fun replaceCapturedSelection(generation: Long, replacementText: String): String {
            if (generation == 0L || replacementText.isEmpty()) {
                return AccessibilityPasteResult.PASTE_REJECTED.reason
            }
            instance?.let {
                return it.performSelectionReplaceInternal(generation, replacementText).reason
            }
            val context = OpenLessAppContext.context ?: return AccessibilityPasteResult.SERVICE_NOT_CONNECTED.reason
            val result = AtomicReference(AccessibilityPasteResult.TIMEOUT)
            val latch = CountDownLatch(1)
            val receiver = object : ResultReceiver(null) {
                override fun onReceiveResult(resultCode: Int, resultData: Bundle?) {
                    result.set(AccessibilityPasteResult.fromCode(resultCode))
                    latch.countDown()
                }
            }
            return try {
                val intent = Intent(context, OpenLessAccessibilityCommandReceiver::class.java).apply {
                    action = OpenLessAccessibilityCommandReceiver.ACTION_REPLACE_CAPTURED_SELECTION
                    putExtra(OpenLessAccessibilityCommandReceiver.EXTRA_RESULT_RECEIVER, receiver)
                    putExtra(OpenLessAccessibilityCommandReceiver.EXTRA_SELECTION_GENERATION, generation)
                    putExtra(OpenLessAccessibilityCommandReceiver.EXTRA_SELECTION_REPLACEMENT, replacementText)
                }
                context.sendBroadcast(intent)
                if (latch.await(SELECTION_COMMAND_TIMEOUT_MS, TimeUnit.MILLISECONDS)) {
                    result.get().reason
                } else {
                    Log.w(TAG, "accessibility selection replace command timed out")
                    AccessibilityPasteResult.TIMEOUT.reason
                }
            } catch (error: Throwable) {
                Log.w(TAG, "send accessibility selection replace command failed", error)
                AccessibilityPasteResult.IPC_PROTOCOL_ERROR.reason
            }
        }

        @JvmStatic
        @Keep
        fun isEnabled(context: Context): Boolean {
            val enabled =
                Settings.Secure.getInt(
                    context.contentResolver,
                    Settings.Secure.ACCESSIBILITY_ENABLED,
                    0,
                ) == 1
            if (!enabled) {
                return false
            }
            val services =
                Settings.Secure.getString(
                    context.contentResolver,
                    Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES,
                ) ?: return false
            return OpenLessAccessibilityComponentIds.enabledListContains(
                services,
                serviceComponentId(),
            )
        }

        @JvmStatic
        @Keep
        fun pingAccessibilityProcess(context: Context): Boolean {
            if (!isEnabled(context)) return false
            if (instance != null) {
                return true
            }
            val pingResult =
                sendAccessibilityCommand(
                    OpenLessAccessibilityCommandReceiver.ACTION_PING,
                    PING_COMMAND_TIMEOUT_MS,
                )
            return pingResult == AccessibilityPasteResult.SUCCESS
        }

        internal fun performPasteFromCommand(pasteText: String? = null): AccessibilityPasteResult {
            return instance?.performPasteToFocusedFieldInternal(pasteText)
                ?: AccessibilityPasteResult.SERVICE_NOT_CONNECTED
        }

        internal fun performPasteFromCommandAsync(
            pasteText: String?,
            callback: (AccessibilityPasteResult) -> Unit,
        ) {
            val service = instance
            if (service == null) {
                callback(AccessibilityPasteResult.SERVICE_NOT_CONNECTED)
                return
            }
            service.performPasteToFocusedFieldAsync(pasteText, callback)
        }

        internal fun captureSelectedTextFromCommand(): String? {
            return instance?.captureSelectedTextFromFocusedNode()
        }

        internal fun captureSelectionTargetFromCommand(): String? {
            return instance?.captureSelectionTargetInternal()
        }

        internal fun replaceCapturedSelectionFromCommand(
            generation: Long,
            replacementText: String,
        ): AccessibilityPasteResult {
            return instance?.performSelectionReplaceInternal(generation, replacementText)
                ?: AccessibilityPasteResult.SERVICE_NOT_CONNECTED
        }

        private fun pasteToFocusedFieldWithResult(pasteText: String): AccessibilityPasteResult {
            instance?.let { service ->
                // Never block the accessibility main looper: paste verification
                // itself is scheduled with Handler.postDelayed on that looper.
                if (Looper.myLooper() == Looper.getMainLooper()) {
                    Log.w(TAG, "sync paste requested on the accessibility main thread")
                    return AccessibilityPasteResult.TIMEOUT
                }
                return service.performPasteToFocusedFieldInternal(pasteText)
            }
            return sendAccessibilityCommand(
                OpenLessAccessibilityCommandReceiver.ACTION_PASTE,
                PASTE_COMMAND_TIMEOUT_MS,
                pasteText,
            )
        }

        private fun sendAccessibilityCommand(
            action: String,
            timeoutMs: Long = PASTE_COMMAND_TIMEOUT_MS,
            pasteText: String? = null,
        ): AccessibilityPasteResult {
            val context =
                OpenLessAppContext.context ?: return AccessibilityPasteResult.SERVICE_NOT_CONNECTED
            val latch = CountDownLatch(1)
            val resultHolder = AtomicReference(AccessibilityPasteResult.TIMEOUT)
            val receiver =
                object : ResultReceiver(null) {
                    override fun onReceiveResult(resultCode: Int, resultData: Bundle?) {
                        resultHolder.set(AccessibilityPasteResult.fromCode(resultCode))
                        latch.countDown()
                    }
                }
            var broadcastSent = false
            return try {
                val intent =
                    Intent(context, OpenLessAccessibilityCommandReceiver::class.java).apply {
                        this.action = action
                        putExtra(
                            OpenLessAccessibilityCommandReceiver.EXTRA_RESULT_RECEIVER,
                            receiver,
                        )
                        if (!pasteText.isNullOrEmpty()) {
                            putExtra(
                                OpenLessAccessibilityCommandReceiver.EXTRA_PASTE_TEXT,
                                pasteText,
                            )
                        }
                    }
                context.sendBroadcast(intent)
                broadcastSent = true
                try {
                    if (!latch.await(timeoutMs, TimeUnit.MILLISECONDS)) {
                        Log.w(TAG, "accessibility command timed out action=$action")
                        AccessibilityPasteResult.TIMEOUT
                    } else {
                        resultHolder.get()
                    }
                } catch (error: InterruptedException) {
                    Thread.currentThread().interrupt()
                    Log.w(
                        TAG,
                        "accessibility command interrupted after broadcast action=$action",
                        error,
                    )
                    AccessibilityPasteResult.IPC_PROTOCOL_ERROR
                }
            } catch (error: Throwable) {
                Log.w(
                    TAG,
                    "send accessibility command failed action=$action broadcastSent=$broadcastSent",
                    error,
                )
                if (broadcastSent) {
                    AccessibilityPasteResult.IPC_PROTOCOL_ERROR
                } else {
                    AccessibilityPasteResult.SERVICE_NOT_CONNECTED
                }
            }
        }

        private fun captureSelectedTextFromAccessibilityProcess(): String {
            val context = OpenLessAppContext.context ?: return ""
            val latch = CountDownLatch(1)
            val selectedText = AtomicReference("")
            val receiver =
                object : ResultReceiver(null) {
                    override fun onReceiveResult(resultCode: Int, resultData: Bundle?) {
                        if (resultCode == AccessibilityPasteResult.SUCCESS.code) {
                            selectedText.set(
                                resultData
                                    ?.getString(
                                        OpenLessAccessibilityCommandReceiver.EXTRA_SELECTED_TEXT
                                    )
                                    .orEmpty()
                            )
                        }
                        latch.countDown()
                    }
                }
            return try {
                val intent =
                    Intent(context, OpenLessAccessibilityCommandReceiver::class.java).apply {
                        action = OpenLessAccessibilityCommandReceiver.ACTION_CAPTURE_SELECTED_TEXT
                        putExtra(
                            OpenLessAccessibilityCommandReceiver.EXTRA_RESULT_RECEIVER,
                            receiver,
                        )
                    }
                context.sendBroadcast(intent)
                if (latch.await(SELECTION_COMMAND_TIMEOUT_MS, TimeUnit.MILLISECONDS)) {
                    selectedText.get()
                } else {
                    Log.w(TAG, "accessibility selection command timed out")
                    ""
                }
            } catch (error: InterruptedException) {
                Thread.currentThread().interrupt()
                Log.w(TAG, "accessibility selection command interrupted", error)
                ""
            } catch (error: Throwable) {
                Log.w(TAG, "send accessibility selection command failed", error)
                ""
            }
        }

        private const val CANDIDATE_PREFS_REFRESH_MS = 3_500L
        private const val BADGE_VISIBILITY_INTERVAL_MS = 150L
        private const val VOCABULARY_ANCHOR_POLL_MS = 1_800L
        private const val VOCABULARY_ANCHOR_STEP_MS = 120L
        private const val VOCABULARY_SETTLE_DEBOUNCE_MS = 700L
        private const val VOCABULARY_MAX_FIELD = 20_000
        private val KEYBOARD_REFRESH_DELAYS_MS = longArrayOf(120L, 360L, 900L, 1600L)
        private const val PASTE_INITIAL_DELAY_MS = 50L
        private const val PASTE_VERIFY_DELAY_MS = 80L
        private const val PASTE_RETRY_COUNT = 3
        private const val PASTE_RETRY_DELAY_MS = 80L
        private const val PASTE_COMMAND_TIMEOUT_MS = 2_000L
        private const val PING_COMMAND_TIMEOUT_MS = 500L
        private const val SELECTION_COMMAND_TIMEOUT_MS = 500L
        private const val MAX_EDITABLE_SEARCH_DEPTH = 8
        private const val TAG = "OpenLessAccessibility"
    }
}
