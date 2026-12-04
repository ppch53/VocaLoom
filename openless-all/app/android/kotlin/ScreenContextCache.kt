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
    private const val IDENTITY_FILE = "vocaloom_foreground_window"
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

    private fun writeAtomically(filesDir: File, name: String, payload: String): Boolean = runCatching {
        val temporary = File(filesDir, "$name.tmp")
        try {
            temporary.writeText(payload)
            temporary.renameTo(File(filesDir, name))
        } finally {
            temporary.delete()
        }
    }.getOrDefault(false)

    fun writeSnapshot(filesDir: File, snapshot: Snapshot): Boolean = runCatching {
        val payload = JSONObject()
            .put("packageName", snapshot.packageName)
            .put("windowIdentity", snapshot.windowIdentity)
            .put("capturedAtMs", snapshot.capturedAtMs)
            .put("text", snapshot.text)
            .toString()
        writeAtomically(filesDir, FILE_NAME, payload)
    }.getOrDefault(false)

    private fun clearFile(filesDir: File, name: String) {
        runCatching { File(filesDir, name).delete() }
        runCatching { File(filesDir, "$name.tmp").delete() }
    }

    fun clearSnapshot(filesDir: File) = clearFile(filesDir, FILE_NAME)

    // Voice learning needs only window identity, independently of document capture.
    fun writeWindowIdentity(filesDir: File, packageName: String, identity: String): Boolean =
        writeAtomically(filesDir, IDENTITY_FILE, "$packageName\n$identity")

    fun clearWindowIdentity(filesDir: File) = clearFile(filesDir, IDENTITY_FILE)

    fun readWindowIdentity(filesDir: File, expectedPackage: String): String? = runCatching {
        val file = File(filesDir, IDENTITY_FILE)
        if (file.length() !in 1..512) return null
        val lines = file.readText().split('\n', limit = 2)
        if (lines.firstOrNull() != expectedPackage) return null
        lines.getOrNull(1)?.takeIf { it.toIntOrNull()?.let { id -> id >= 0 } == true }
    }.getOrNull()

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
