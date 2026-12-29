package com.openless.app

import android.Manifest
import android.app.Activity
import android.content.pm.PackageManager
import android.graphics.Typeface
import android.os.Bundle
import android.util.Log
import android.view.Gravity
import android.widget.LinearLayout
import android.widget.TextView

class MicrophonePermissionActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        showPermissionChrome(
            voiceUi("需要麦克风权限", "Microphone access"),
            voiceUi("VocaLoom 需要麦克风才能进行语音输入。", "VocaLoom needs the microphone for voice input."),
        )
        if (
            checkSelfPermission(Manifest.permission.RECORD_AUDIO) ==
                PackageManager.PERMISSION_GRANTED
        ) {
            OpenLessPermissionBridge.resolveRecordAudioPermission(true)
            finish()
            return
        }
        requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), REQUEST_RECORD_AUDIO)
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray,
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode != REQUEST_RECORD_AUDIO) {
            return
        }
        val granted =
            grantResults.isNotEmpty() && grantResults[0] == PackageManager.PERMISSION_GRANTED
        Log.i(TAG, "RECORD_AUDIO permission result granted=$granted")
        OpenLessPermissionBridge.resolveRecordAudioPermission(granted)
        finish()
    }

    override fun onDestroy() {
        if (isFinishing) {
            OpenLessPermissionBridge.resolveRecordAudioPermission(
                checkSelfPermission(Manifest.permission.RECORD_AUDIO) ==
                    PackageManager.PERMISSION_GRANTED
            )
        }
        super.onDestroy()
    }

    private fun showPermissionChrome(title: String, body: String) {
        val pad = voiceDp(24)
        setContentView(
            LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                gravity = Gravity.CENTER
                setPadding(pad, pad, pad, pad)
                setBackgroundColor(voiceTone(0xffeef1f8, 0xff151823))
                addView(TextView(this@MicrophonePermissionActivity).apply {
                    text = "VocaLoom"
                    textSize = 13f
                    setTextColor(voiceAccent)
                    setTypeface(typeface, Typeface.BOLD)
                    gravity = Gravity.CENTER
                })
                addView(TextView(this@MicrophonePermissionActivity).apply {
                    text = title
                    textSize = 22f
                    setTextColor(voiceInk)
                    setTypeface(typeface, Typeface.BOLD)
                    gravity = Gravity.CENTER
                    setPadding(0, voiceDp(10), 0, voiceDp(8))
                })
                addView(TextView(this@MicrophonePermissionActivity).apply {
                    text = body
                    textSize = 15f
                    setTextColor(voiceMuted)
                    gravity = Gravity.CENTER
                })
            },
        )
    }

    companion object {
        private const val TAG = "OpenLessMicPermission"
        private const val REQUEST_RECORD_AUDIO = 9101
    }
}
