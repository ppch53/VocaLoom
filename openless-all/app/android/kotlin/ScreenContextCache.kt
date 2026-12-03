package com.openless.app

import java.io.File
import org.json.JSONObject
import org.json.JSONTokener

internal object ScreenContextCache {
    const val TTL_MS = 12_000L
    const val COLLECT_MIN_INTERVAL_MS = 1_500L
    const val MAX_NODES = 180
    const val MAX_RAW_CHARS = 2_400
    const val MAX_LINE_CHARS = 180

    private const val FILE_NAME = "vocaloom_screen_context.json"
    private const val TEMP_NAME = "$FILE_NAME.tmp"
    private const val MAX_FILE_BYTES = 16_384L
    private val whitespace = Regex("[\\p{Z}\\s]+")

    data class Snapshot(
        val packageName: String,
        val windowIdentity: String,
        val capturedAtMs: Long,
        val text: String,
    )

    class VisibleText {
        private val text = StringBuilder()
        private val seen = HashSet<String>()
        val isFull: Boolean get() = text.length >= MAX_RAW_CHARS - 1

        fun add(value: CharSequence) {
            for (raw in value.take(MAX_RAW_CHARS).lineSequence()) {
                val separator = if (text.isEmpty()) 0 else 1
                val remaining = MAX_RAW_CHARS - text.length - separator
                if (remaining <= 0) break
                val line = whitespace.replace(raw, " ").trim().take(MAX_LINE_CHARS)
                    .trimEnd().trimIncompleteCharacter()
                if (!line.codePoints().anyMatch(Character::isLetter) || !seen.add(line)) continue
                val clipped = line.take(remaining).trimEnd().trimIncompleteCharacter()
                if (clipped.isBlank()) break
                if (separator != 0) text.append('\n')
                text.append(clipped)
                if (clipped.length < line.length) break
            }
        }

        fun result(): String = text.toString()

        private fun String.trimIncompleteCharacter(): String =
            if (lastOrNull()?.isHighSurrogate() == true) dropLast(1) else this
    }

    fun writeSnapshot(filesDir: File, snapshot: Snapshot): Boolean = runCatching {
        val temporary = File(filesDir, TEMP_NAME)
        try {
            temporary.writeText(
                JSONObject()
                    .put("packageName", snapshot.packageName)
                    .put("windowIdentity", snapshot.windowIdentity)
                    .put("capturedAtMs", snapshot.capturedAtMs)
                    .put("text", snapshot.text)
                    .toString(),
            )
            temporary.renameTo(File(filesDir, FILE_NAME))
        } finally {
            temporary.delete()
        }
    }.getOrDefault(false)

    fun clearSnapshot(filesDir: File) {
        runCatching { File(filesDir, FILE_NAME).delete() }
        runCatching { File(filesDir, TEMP_NAME).delete() }
    }

    fun readValidSnapshot(filesDir: File, expectedPackage: String, nowMs: Long): Snapshot? =
        runCatching {
            val file = File(filesDir, FILE_NAME)
            if (file.length() !in 1..MAX_FILE_BYTES) return null
            val tokens = JSONTokener(file.readText())
            val json = tokens.nextValue() as? JSONObject ?: return null
            if (tokens.nextClean() != '\u0000') return null
            val packageName = json.get("packageName") as? String ?: return null
            val windowIdentity = json.get("windowIdentity") as? String ?: return null
            val timestamp = json.get("capturedAtMs")
            val capturedAtMs = when (timestamp) {
                is Long -> timestamp
                is Int -> timestamp.toLong()
                else -> return null
            }
            if (packageName.isBlank() || packageName != expectedPackage ||
                capturedAtMs !in 1..nowMs || nowMs - capturedAtMs > TTL_MS
            ) return null
            val text = json.get("text") as? String ?: return null
            if (text.isBlank() || text.length > MAX_RAW_CHARS) return null
            Snapshot(packageName, windowIdentity, capturedAtMs, text)
        }.getOrNull()
}
