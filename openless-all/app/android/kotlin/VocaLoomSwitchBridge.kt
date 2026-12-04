package com.openless.app

import android.content.Context
import android.os.SystemClock
import java.util.concurrent.atomic.AtomicLong

internal object VocaLoomSwitchBridge {
    private const val PREFS_STORE = "openless_ime_ui"
    private const val NO_ARM = Long.MIN_VALUE
    private val autoRecordUntilMs = AtomicLong(NO_ARM)

    fun armAutoRecordOnNextShow(
        windowMs: Long = 2_800L,
        nowMs: Long = SystemClock.elapsedRealtime(),
    ) {
        autoRecordUntilMs.set(nowMs + windowMs)
    }

    fun clearAutoRecordArm() {
        autoRecordUntilMs.set(NO_ARM)
    }

    fun consumeAutoRecordArm(nowMs: Long = SystemClock.elapsedRealtime()): Boolean =
        autoRecordUntilMs.getAndSet(NO_ARM) > nowMs

    fun isAutoRecordOnSwitchEnabled(context: Context): Boolean =
        preferences(context).getBoolean("vocaloom_auto_record_on_switch", true)

    fun isCandidateTileEnabled(context: Context): Boolean =
        preferences(context).getBoolean("vocaloom_candidate_tile_enabled", true)

    fun candidateTileYOffsetDp(context: Context): Int =
        clampCandidateTileYOffsetDp(preferences(context).getInt("vocaloom_candidate_tile_y_offset_dp", 0))

    fun vocaloomImeComponentId(context: Context): String =
        "${context.packageName}/${OpenLessImeService::class.java.name}"

    internal fun clampCandidateTileYOffsetDp(offsetDp: Int): Int = offsetDp.coerceIn(-16, 28)

    private fun preferences(context: Context) =
        context.getSharedPreferences(PREFS_STORE, Context.MODE_PRIVATE)
}
