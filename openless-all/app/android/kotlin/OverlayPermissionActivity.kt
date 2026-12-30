package com.openless.app

import android.app.Activity
import android.content.Intent
import android.graphics.Typeface
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.view.Gravity
import android.widget.LinearLayout
import android.widget.TextView

/**
 * Walks the user through granting SYSTEM_ALERT_WINDOW. The Rust command
 * request_android_overlay_permission launches this Activity via an Intent.
 */
class OverlayPermissionActivity : Activity() {

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val pad = voiceDp(24)
        setContentView(
            LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                gravity = Gravity.CENTER
                setPadding(pad, pad, pad, pad)
                setBackgroundColor(voiceTone(0xffeef1f8, 0xff151823))
                addView(TextView(this@OverlayPermissionActivity).apply {
                    text = "VocaLoom"
                    textSize = 13f
                    setTextColor(voiceAccent)
                    setTypeface(typeface, Typeface.BOLD)
                    gravity = Gravity.CENTER
                })
                addView(TextView(this@OverlayPermissionActivity).apply {
                    text = voiceUi("需要悬浮窗权限", "Overlay permission")
                    textSize = 22f
                    setTextColor(voiceInk)
                    setTypeface(typeface, Typeface.BOLD)
                    gravity = Gravity.CENTER
                    setPadding(0, voiceDp(10), 0, voiceDp(8))
                })
                addView(TextView(this@OverlayPermissionActivity).apply {
                    text = voiceUi(
                        "接下来会打开系统设置，请允许 VocaLoom 显示在其他应用上层。",
                        "System settings will open next. Allow VocaLoom to appear over other apps.",
                    )
                    textSize = 15f
                    setTextColor(voiceMuted)
                    gravity = Gravity.CENTER
                })
            },
        )
        if (
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.M &&
                !OpenLessPermissionBridge.canDrawOverlaysSafely(this)
        ) {
            val intent =
                Intent(
                    Settings.ACTION_MANAGE_OVERLAY_PERMISSION,
                    Uri.parse("package:$packageName"),
                )
            startActivity(intent)
        }
        finish()
    }
}
