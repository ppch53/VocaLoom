package com.openless.app

import org.json.JSONArray

internal object LearnedBadgePolicy {
    const val DISPLAY_MS = 4_500L
    const val FADE_MS = 180L
    private const val MAX_WORDS = 2
    private const val MAX_TERM_LENGTH = 10

    data class Notice(val dictionaryId: String, val phrase: String, val expiresAtMs: Long)
    data class Cutout(val left: Int, val right: Int)
    data class Placement(val x: Int, val y: Int, val maxWidth: Int)

    fun select(json: String, nowMs: Long): List<Notice> {
        val array = runCatching { JSONArray(json) }.getOrNull() ?: return emptyList()
        return (array.length() - 1 downTo 0).asSequence()
            .mapNotNull(array::optJSONObject)
            .mapNotNull { entry ->
                val expires = entry.optLong("expiresAtMs")
                val id = (entry.opt("dictionaryId") as? String)?.trim().orEmpty()
                val phrase = (entry.opt("phrase") as? String).orEmpty()
                    .map { if (it.isISOControl() || it.isWhitespace()) ' ' else it }
                    .joinToString("").replace(Regex(" +"), " ").trim()
                if (expires <= nowMs || id.isEmpty() || phrase.isEmpty()) null
                else Notice(id, phrase, expires)
            }
            .sortedByDescending { it.expiresAtMs }
            .distinctBy { it.dictionaryId }
            .take(MAX_WORDS)
            .toList()
    }

    fun terms(notices: List<Notice>): String = notices.joinToString(" · ") { notice ->
        val phrase = notice.phrase
        if (phrase.codePointCount(0, phrase.length) <= MAX_TERM_LENGTH) phrase
        else phrase.substring(0, phrase.offsetByCodePoints(0, MAX_TERM_LENGTH - 1)) + "…"
    }

    fun place(
        screenWidth: Int,
        statusHeight: Int,
        badgeHeight: Int,
        clockWidth: Int,
        maxBadgeWidth: Int,
        minBadgeWidth: Int,
        cutoutGap: Int,
        cutouts: List<Cutout>,
    ): Placement? {
        if (screenWidth <= 0 || statusHeight <= 0 || badgeHeight <= 0) return null
        var left = clockWidth
        var right = screenWidth / 2
        for (cutout in cutouts.sortedBy { it.left }) {
            if (cutout.right <= 0 || cutout.left >= right) continue
            if (cutout.left <= left + cutoutGap) {
                // A left-edge cutout can move the clock itself.
                left = maxOf(left, cutout.right + clockWidth + cutoutGap)
            } else {
                right = minOf(right, cutout.left - cutoutGap)
            }
        }
        val width = minOf(right - left, maxBadgeWidth)
        // Horizontal slot still uses the status-bar band; the service places the
        // taller undo chip just below that band so the tap target can exceed 24dp.
        return if (width >= minBadgeWidth) Placement(left, (statusHeight - minOf(badgeHeight, statusHeight)) / 2, width) else null
    }
}
