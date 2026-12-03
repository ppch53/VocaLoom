package com.openless.app

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class ScreenContextCacheTest {
    @get:Rule
    val folder = TemporaryFolder()

    private val snapshot = ScreenContextCache.Snapshot("example.editor", "41", 30_000L, "可见正文\nVocaLoom")

    @Test
    fun roundTripsAndReplacesASnapshot() {
        val files = folder.root
        assertTrue(ScreenContextCache.writeSnapshot(files, snapshot))
        assertEquals(snapshot, ScreenContextCache.readValidSnapshot(files, snapshot.packageName, 30_500L))

        val replacement = snapshot.copy(windowIdentity = "42", text = "新的聊天内容")
        assertTrue(ScreenContextCache.writeSnapshot(files, replacement))
        assertEquals(replacement, ScreenContextCache.readValidSnapshot(files, snapshot.packageName, 30_500L))
        assertEquals(listOf("vocaloom_screen_context.json"), files.list()?.toList())
    }

    @Test
    fun rejectsADifferentPackageAFutureTimestampAndExpiredContent() {
        val files = folder.root
        assertTrue(ScreenContextCache.writeSnapshot(files, snapshot))
        assertNull(ScreenContextCache.readValidSnapshot(files, "example.other", 30_001L))
        assertNull(ScreenContextCache.readValidSnapshot(files, snapshot.packageName, 29_999L))
        assertEquals(snapshot, ScreenContextCache.readValidSnapshot(files, snapshot.packageName, 42_000L))
        assertNull(ScreenContextCache.readValidSnapshot(files, snapshot.packageName, 42_001L))
    }

    @Test
    fun clearingRemovesTheCacheAndAnyTemporaryFile() {
        val files = folder.root
        assertTrue(ScreenContextCache.writeSnapshot(files, snapshot))
        val temporary = File(files, "vocaloom_screen_context.json.tmp")
        temporary.writeText("interrupted write")
        ScreenContextCache.clearSnapshot(files)
        assertNull(ScreenContextCache.readValidSnapshot(files, snapshot.packageName, 30_001L))
        assertFalse(temporary.exists())
    }

    @Test
    fun ignoresMalformedBlankOrOversizedData() {
        val files = folder.root
        val cache = File(files, "vocaloom_screen_context.json")
        cache.writeText("{")
        assertNull(ScreenContextCache.readValidSnapshot(files, snapshot.packageName, 30_001L))
        assertTrue(ScreenContextCache.writeSnapshot(files, snapshot))
        cache.appendText(" invalid")
        assertNull(ScreenContextCache.readValidSnapshot(files, snapshot.packageName, 30_001L))
        for (text in listOf("  \n  ", "字".repeat(ScreenContextCache.MAX_RAW_CHARS + 1))) {
            assertTrue(ScreenContextCache.writeSnapshot(files, snapshot.copy(text = text)))
            assertNull(ScreenContextCache.readValidSnapshot(files, snapshot.packageName, 30_001L))
        }
    }

    @Test
    fun foldsSpacesAndDropsRepeatedLinesAndUiNoise() {
        val text = ScreenContextCache.VisibleText()
        text.add("  Project\t VocaLoom  \n12:45\n···\n  最新讨论 ")
        text.add(" Project VocaLoom\n 最新讨论\n下一行正文 ")
        assertEquals("Project VocaLoom\n最新讨论\n下一行正文", text.result())
    }

    @Test
    fun capsIndividualLinesAndTheWholeSnapshotWithoutSplittingEmoji() {
        val text = ScreenContextCache.VisibleText()
        text.add("a".repeat(ScreenContextCache.MAX_LINE_CHARS - 1) + "😀")
        assertEquals(ScreenContextCache.MAX_LINE_CHARS - 1, text.result().length)
        repeat(20) { line -> text.add("$line " + "文".repeat(200)) }
        assertEquals(ScreenContextCache.MAX_RAW_CHARS, text.result().length)
        assertTrue(text.result().lines().all { it.length <= ScreenContextCache.MAX_LINE_CHARS })
    }
}
