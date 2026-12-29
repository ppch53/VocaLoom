package com.openless.app

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.content.res.ColorStateList
import android.content.res.Configuration
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.view.Gravity
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.WindowManager
import android.view.inputmethod.InputMethodManager
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.SeekBar
import android.widget.Switch
import android.widget.TextView
import android.widget.Toast
import kotlin.math.roundToInt

/** Native preferences for the VocaLoom voice panel. */
class OpenLessKeyboardSettingsActivity : Activity() {
    private val prefs by lazy { getSharedPreferences(OpenLessImeService.PREFS, MODE_PRIVATE) }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        title = "VocaLoom"
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            window.setDecorFitsSystemWindows(false)
        }
    }

    override fun onResume() {
        super.onResume()
        showSettings()
    }

    private fun showSettings() {
        val layout = column().apply { setPadding(voiceDp(18), voiceDp(12), voiceDp(18), voiceDp(22)) }
        layout.addView(voiceLabel(voiceUi("语音键盘", "Voice keyboard"), 25f, voiceInk).apply {
            setTypeface(typeface, Typeface.BOLD)
            setPadding(voiceDp(3), voiceDp(5), voiceDp(3), voiceDp(12))
            accessibilityHeading()
        })
        layout.addView(card(voiceUi("系统输入法", "System input method")) {
            val inputMethods = getSystemService(InputMethodManager::class.java)
            val active = Settings.Secure.getString(contentResolver, Settings.Secure.DEFAULT_INPUT_METHOD)
                ?.startsWith("$packageName/") == true
            val enabled = inputMethods?.enabledInputMethodList?.any { it.packageName == packageName } == true
            val status = when {
                active -> voiceUi("正在使用 VocaLoom", "VocaLoom is active")
                enabled -> voiceUi("已启用，当前使用其他输入法", "Enabled, another keyboard is active")
                else -> voiceUi("请先在系统设置启用 VocaLoom", "Enable VocaLoom in system settings")
            }
            addView(voiceLabel(status, 14f, voiceMuted))
            link(voiceUi("管理输入法", "Manage input methods")) {
                startActivity(Intent(Settings.ACTION_INPUT_METHOD_SETTINGS))
            }
            if (enabled && !active) {
                link(voiceUi("选择当前输入法", "Choose the active keyboard")) {
                    inputMethods?.showInputMethodPicker()
                }
            }
        }, cardParams())
        layout.addView(card(voiceUi("键盘切换体验", "Keyboard switching")) {
            toggle(voiceUi("切回后自动开录", "Record when switching back"),
                "vocaloom_auto_record_on_switch", VocaLoomSwitchBridge.isAutoRecordOnSwitchEnabled(this@OpenLessKeyboardSettingsActivity)) {
                if (!it) VocaLoomSwitchBridge.clearAutoRecordArm()
            }
            toggle(voiceUi("选词栏切换格", "Candidate strip switch"),
                "vocaloom_candidate_tile_enabled", VocaLoomSwitchBridge.isCandidateTileEnabled(this@OpenLessKeyboardSettingsActivity))
        }, cardParams())
        layout.addView(card(voiceUi("尺寸、位置与触感", "Size, position and haptics")) {
            slider(voiceUi("切换格纵向偏移", "Switch position"),
                "vocaloom_candidate_tile_y_offset_dp", -16, 28,
                VocaLoomSwitchBridge.candidateTileYOffsetDp(this@OpenLessKeyboardSettingsActivity))
            slider(voiceUi("语音面板高度", "Voice panel height"), OpenLessImeService.PREF_KEYBOARD_HEIGHT_DP,
                OpenLessImeService.MIN_KEYBOARD_HEIGHT_DP, OpenLessImeService.MAX_KEYBOARD_HEIGHT_DP,
                OpenLessImeService.panelHeightDp(this@OpenLessKeyboardSettingsActivity))
            slider(voiceUi("底部抬高", "Bottom offset"), OpenLessImeService.PREF_KEYBOARD_RAISE_DP,
                OpenLessImeService.MIN_KEYBOARD_RAISE_DP, OpenLessImeService.MAX_KEYBOARD_RAISE_DP,
                OpenLessImeService.raiseHeightDp(this@OpenLessKeyboardSettingsActivity))
            toggle(voiceUi("按键震动", "Key vibration"), "key_haptic_enabled", prefs.getBoolean("key_haptic_enabled", true))
        }, cardParams())
        layout.addView(card(voiceUi("无弹窗切换与权限", "Switching without a picker")) {
            val state = OpenLessShizukuBridge.detectState(this@OpenLessKeyboardSettingsActivity)
            val shizuku = when (state) {
                OpenLessShizukuBridge.ShizukuState.Authorized -> voiceUi("已授权", "Authorized")
                OpenLessShizukuBridge.ShizukuState.NotAuthorized -> voiceUi("未授权", "Permission required")
                OpenLessShizukuBridge.ShizukuState.NotInstalled -> voiceUi("未安装", "Not installed")
                OpenLessShizukuBridge.ShizukuState.NotRunning -> voiceUi("未运行", "Not running")
                OpenLessShizukuBridge.ShizukuState.BinderDead -> voiceUi("连接已断开", "Disconnected")
            }
            addView(voiceLabel("Shizuku · " + shizuku, 15f, voiceInk).apply { setPadding(0, voiceDp(8), 0, voiceDp(5)) })
            if (state == OpenLessShizukuBridge.ShizukuState.NotAuthorized) {
                link(voiceUi("授权 Shizuku", "Authorize Shizuku")) {
                    if (!OpenLessShizukuBridge.requestPermission(this@OpenLessKeyboardSettingsActivity)) {
                        Toast.makeText(context, voiceUi("请在 Shizuku 中检查授权", "Check permissions in Shizuku"), Toast.LENGTH_SHORT).show()
                    }
                }
            }
            link(voiceUi("系统无障碍设置", "System accessibility settings")) {
                startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS))
            }
            link(voiceUi("打开 VocaLoom", "Open VocaLoom")) { OpenLessBackendWarmupActivity.openSettings(this@OpenLessKeyboardSettingsActivity) }
        }, cardParams())
        setContentView(ScrollView(this).apply {
            isFillViewport = true
            setBackgroundColor(voiceTone(0xffeef1f8, 0xff151823))
            addView(layout)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                setOnApplyWindowInsetsListener { view, insets ->
                    val bars = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
                    view.setPadding(bars.left, bars.top, bars.right, bars.bottom)
                    val mask = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS or
                        WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
                    val appearance = if (voiceIsDark) 0 else mask
                    view.windowInsetsController?.let { controller ->
                        if (controller.systemBarsAppearance and mask != appearance) {
                            controller.setSystemBarsAppearance(appearance, mask)
                        }
                    }
                    insets
                }
                requestApplyInsets()
            } else {
                @Suppress("DEPRECATION")
                setOnApplyWindowInsetsListener { view, insets ->
                    view.setPadding(
                        insets.systemWindowInsetLeft,
                        insets.systemWindowInsetTop,
                        insets.systemWindowInsetRight,
                        insets.systemWindowInsetBottom,
                    )
                    insets
                }
                requestApplyInsets()
            }
        })
    }

    private fun LinearLayout.toggle(title: String, key: String, value: Boolean, saved: (Boolean) -> Unit = {}) {
        addView(Switch(context).apply {
            text = title
            textSize = 15f
            setTextColor(voiceInk)
            minHeight = voiceDp(48)
            switchPadding = voiceDp(12)
            isChecked = value
            setOnCheckedChangeListener { _, checked ->
                if (write { putBoolean(key, checked) }) saved(checked)
            }
        }, LinearLayout.LayoutParams(MATCH, WRAP))
    }

    private fun LinearLayout.slider(title: String, key: String, min: Int, max: Int, value: Int) {
        val reading = voiceLabel("$value dp", 14f, voiceMuted)
        addView(LinearLayout(context).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(voiceLabel(title, 15f, voiceInk), LinearLayout.LayoutParams(0, WRAP, 1f))
            addView(reading)
        }, LinearLayout.LayoutParams(MATCH, WRAP).apply { topMargin = voiceDp(7) })
        addView(SeekBar(context).apply {
            this.max = max - min
            progress = value - min
            contentDescription = title
            progressTintList = ColorStateList.valueOf(voiceAccent)
            thumbTintList = ColorStateList.valueOf(voiceAccent)
            setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
                private var dragging = false

                override fun onStartTrackingTouch(bar: SeekBar) { dragging = true }

                override fun onStopTrackingTouch(bar: SeekBar) {
                    dragging = false
                    write { putInt(key, min + bar.progress) }
                }

                override fun onProgressChanged(bar: SeekBar, progress: Int, fromUser: Boolean) {
                    val next = min + progress
                    reading.text = "$next dp"
                    if (fromUser && !dragging) write { putInt(key, next) }
                }
            })
        }, LinearLayout.LayoutParams(MATCH, voiceDp(48)))
    }

    private fun LinearLayout.link(title: String, action: () -> Unit) {
        addView(voiceLabel(title, 15f, voiceAccent).apply {
            minHeight = voiceDp(48)
            gravity = Gravity.CENTER_VERTICAL
            setOnClickListener { action() }
            background = RippleDrawable(ColorStateList.valueOf(voiceTone(0x18063084, 0x229cbeff)), null, voiceShape(Color.WHITE, 12))
        }, LinearLayout.LayoutParams(MATCH, WRAP))
    }

    private fun write(change: SharedPreferences.Editor.() -> Unit): Boolean {
        val saved = OpenLessMigrationState.settings { prefs.edit().apply(change).apply() }
        if (!saved) {
            Toast.makeText(this, voiceUi("正在迁移设置，请稍后重试", "Settings are being migrated. Try again shortly."), Toast.LENGTH_SHORT).show()
            window.decorView.post(::showSettings)
        }
        return saved
    }

    private fun card(title: String, content: LinearLayout.() -> Unit) = column().apply {
        setPadding(voiceDp(15), voiceDp(12), voiceDp(15), voiceDp(8))
        background = voiceShape(voiceTone(0xfffafbff, 0xff22293a), 20)
        addView(voiceLabel(title, 16f, voiceInk).apply {
            setTypeface(typeface, Typeface.BOLD)
            setPadding(0, 0, 0, voiceDp(4))
            accessibilityHeading()
        })
        content()
    }

    private fun TextView.accessibilityHeading() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) isAccessibilityHeading = true
    }

    private fun cardParams() = LinearLayout.LayoutParams(MATCH, WRAP).apply { bottomMargin = voiceDp(12) }
    private fun column() = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }

    private companion object {
        const val MATCH = ViewGroup.LayoutParams.MATCH_PARENT
        const val WRAP = ViewGroup.LayoutParams.WRAP_CONTENT
    }
}

internal fun Context.voiceDp(value: Int): Int = (value * resources.displayMetrics.density).roundToInt()

@Suppress("DEPRECATION")
internal fun Context.voiceNavigationBottom(insets: WindowInsets?): Int {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return insets?.systemWindowInsetBottom ?: 0
    val types = WindowInsets.Type.navigationBars() or WindowInsets.Type.mandatorySystemGestures()
    val reported = insets?.getInsetsIgnoringVisibility(types)?.bottom ?: 0
    if (reported > 0 || Build.VERSION.SDK_INT < Build.VERSION_CODES.VANILLA_ICE_CREAM) return reported
    // With edge-to-edge the IME can attach before the first nonzero inset dispatch.
    val metrics = getSystemService(WindowManager::class.java)?.currentWindowMetrics?.windowInsets
    val navigation = metrics?.getInsetsIgnoringVisibility(types)?.bottom ?: 0
    return if (navigation > 0) navigation else voiceDp(24)
}

internal fun Context.voiceUi(zh: String, en: String): String {
    val locale = getSharedPreferences(OpenLessImeService.PREFS, Context.MODE_PRIVATE)
        .getString("locale", null)?.takeUnless { it.isBlank() || it == "system" }
        ?: resources.configuration.locales[0]?.language.orEmpty()
    return if (locale.startsWith("zh", ignoreCase = true)) zh else en
}

internal val Context.voiceIsDark get() =
    resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK == Configuration.UI_MODE_NIGHT_YES

internal fun Context.voiceTone(light: Long, dark: Long): Int = if (voiceIsDark) dark.toInt() else light.toInt()

internal val Context.voiceInk get() = voiceTone(0xff182238, 0xfff0f4fc)
internal val Context.voiceMuted get() = voiceTone(0xff505d76, 0xffb7c6dd)
internal val Context.voiceAccent get() = voiceTone(0xff244f9c, 0xffa6beff)

internal fun Context.voiceShape(color: Int, radius: Int) = GradientDrawable().apply {
    setColor(color)
    cornerRadius = voiceDp(radius).toFloat()
}

internal fun Context.voiceLabel(value: String, size: Float, color: Int) = TextView(this).apply {
    text = value
    textSize = size
    setTextColor(color)
}
