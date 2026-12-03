package com.openless.app

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.ResultReceiver
import android.util.Log
import android.view.inputmethod.InputMethodManager
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException

private const val SWITCH_TO_VOCALOOM = "switch_to_vocaloom"

/** Runs in the main process, where Core owns consent, generations and vocabulary. */
class OpenLessVocabularyReceiver : BroadcastReceiver() {
    @Suppress("DEPRECATION")
    override fun onReceive(context: Context, intent: Intent?) {
        if (intent == null) return
        val reply = intent.getParcelableExtra("reply") as? ResultReceiver ?: return
        val operation = intent.getStringExtra("operation")
        if (operation == SWITCH_TO_VOCALOOM) {
            switchToVocaLoom(context.applicationContext, reply)
            return
        }
        val response = Bundle()
        val ok = try {
            when (operation) {
                "current" -> {
                    response.putLong("generation", OpenLessNative.nativeCurrentVocabularyObservation())
                    true
                }
                "stop" -> {
                    val generation = intent.getLongExtra("generation", 0)
                    if (intent.getBooleanExtra("closeWindow", false)) {
                        OpenLessNative.nativeVocabularyObservationBoundary(generation, DISCARD_WINDOW)
                    } else {
                        OpenLessNative.nativeStopVocabularyObservation(generation)
                    }
                    true
                }
                "active" -> {
                    // elapsedRealtime is shared across processes. Timestamp before the
                    // native query so IPC latency can only shorten the observation.
                    val now = android.os.SystemClock.elapsedRealtime()
                    val generation = intent.getLongExtra("generation", 0)
                    val remaining = OpenLessNative.nativeVocabularyObservationRemainingMs(generation)
                    response.putLong("deadline", now + remaining)
                    val pkg = intent.getStringExtra("packageName")
                    val window = intent.getStringExtra("windowIdentity")
                    remaining > 0L && (pkg == null || window != null &&
                        OpenLessNative.nativeBindVocabularyWindow(generation, pkg, window))
                }
                "observe" -> {
                    val text = intent.getStringExtra("text")
                    val generation = intent.getLongExtra("generation", 0)
                    if (text?.isEmpty() == true && OpenLessNative.nativeVocabularyObservationAnchored(generation)) {
                        intent.getStringExtra("previousText")?.takeIf { it.length <= 20_000 }?.let {
                            OpenLessNative.nativeObserveVocabularyText(generation, it)
                        }
                    }
                    val alive = text != null && text.length <= 20_000 &&
                        OpenLessNative.nativeObserveVocabularyText(generation, text)
                    if (alive) response.putBoolean("anchored", OpenLessNative.nativeVocabularyObservationAnchored(generation))
                    alive
                }
                "focus_lost", "window_closed" -> {
                    val generation = intent.getLongExtra("generation", 0)
                    intent.getStringExtra("text")?.takeIf { it.length <= 20_000 }?.let { text ->
                        OpenLessNative.nativeObserveVocabularyText(generation, text)
                    }
                    OpenLessNative.nativeVocabularyObservationBoundary(
                        generation, if (operation == "window_closed") WINDOW_CLOSED else FOCUS_LOST,
                    )
                    true
                }
                "pending" -> {
                    response.putString("json", OpenLessNative.nativePendingVocabularySuggestions())
                    true
                }
                "pending_learned" -> {
                    response.putString("json", OpenLessNative.nativePendingAutoLearned())
                    true
                }
                "undo_learned" -> {
                    val ids = intent.getStringArrayExtra("dictionaryIds")?.asList()
                        ?: listOfNotNull(intent.getStringExtra("dictionaryId"))
                    val undone = ids.asSequence().filter { it.isNotBlank() }.distinct().take(2)
                        .filter(OpenLessNative::nativeUndoAutoLearned).toList()
                    response.putStringArray("undoneIds", undone.toTypedArray())
                    undone.isNotEmpty()
                }
                "resolve" -> OpenLessNative.nativeResolveVocabularySuggestion(intent.getStringExtra("id").orEmpty(), intent.getBooleanExtra("accept", false))
                "tile_prefs" -> {
                    response.putBoolean("enabled", VocaLoomSwitchBridge.isCandidateTileEnabled(context))
                    response.putInt("yOffsetDp", VocaLoomSwitchBridge.candidateTileYOffsetDp(context))
                    true
                }
                else -> false
            }
        } catch (_: Throwable) { false }
        reply.send(if (ok) 1 else 0, response)
    }

    private fun switchToVocaLoom(app: Context, reply: ResultReceiver) {
        val pending = goAsync()
        val handler = Handler(Looper.getMainLooper())

        fun finishSwitch(switched: Boolean) {
            try {
                if (!switched) {
                    runCatching {
                        app.getSystemService(InputMethodManager::class.java)?.showInputMethodPicker()
                    }.onFailure { Log.w(TAG, "open input method picker failed", it) }
                }
                reply.send(if (switched) 1 else 0, Bundle())
            } finally {
                pending.finish()
            }
        }

        try {
            switchExecutor.execute {
                val switched = runCatching {
                    if (VocaLoomSwitchBridge.isAutoRecordOnSwitchEnabled(app)) {
                        VocaLoomSwitchBridge.armAutoRecordOnNextShow()
                    } else {
                        VocaLoomSwitchBridge.clearAutoRecordArm()
                    }
                    OpenLessShizukuBridge.switchInputMethod(app, VocaLoomSwitchBridge.vocaloomImeComponentId(app))
                }.onFailure { Log.w(TAG, "switch input method failed", it) }.getOrDefault(false)
                if (!switched) VocaLoomSwitchBridge.clearAutoRecordArm()
                if (!handler.post { finishSwitch(switched) }) pending.finish()
            }
        } catch (error: RejectedExecutionException) {
            Log.w(TAG, "schedule input method switch failed", error)
            finishSwitch(false)
        }
    }

    private companion object {
        const val TAG = "OpenLessVocabularyReceiver"
        const val FOCUS_LOST = 1
        const val WINDOW_CLOSED = 2
        const val DISCARD_WINDOW = 3
        val switchExecutor = Executors.newSingleThreadExecutor { Thread(it, "vocaloom-ime-switch") }
    }
}

/** Explicit non-exported IPC. No Rust singleton is accessed from :accessibility. */
internal object OpenLessVocabularyIpc {
    // The asynchronous switch can wait for UserService binding, execution, and fallback.
    private const val SWITCH_REPLY_TIMEOUT_MS = 25_000L

    fun request(context: Context, operation: String, data: Bundle = Bundle(), callback: (Boolean, Bundle?) -> Unit) {
        val handler = Handler(Looper.getMainLooper())
        var completed = false // read and written only on this handler's looper
        val timeout = Runnable {
            if (!completed) { completed = true; callback(false, null) }
        }
        val reply = object : ResultReceiver(handler) {
            override fun onReceiveResult(resultCode: Int, resultData: Bundle?) {
                if (completed) return
                completed = true
                handler.removeCallbacks(timeout)
                callback(resultCode == 1, resultData)
            }
        }
        handler.postDelayed(timeout, if (operation == SWITCH_TO_VOCALOOM) SWITCH_REPLY_TIMEOUT_MS else 500L)
        try {
            context.sendBroadcast(Intent(context, OpenLessVocabularyReceiver::class.java).apply {
                putExtras(data)
                putExtra("operation", operation)
                putExtra("reply", reply)
            })
        } catch (_: Throwable) {
            handler.removeCallbacks(timeout)
            if (!completed) { completed = true; callback(false, null) }
        }
    }
}
